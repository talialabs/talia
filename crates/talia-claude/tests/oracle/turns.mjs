// Runs upstream's adapter, with its real query runner and the real SDK, against
// fake-claude.mjs, and records into tests/fixtures/turns.json how it starts the
// CLI, every line it writes to it, and the order of the events it emits.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { adapters, bare, crate, load } from "./upstream.mjs";
import { scenarios } from "./scenarios.mjs";

const Effect = await bare("effect/Effect");
const Exit = await bare("effect/Exit");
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

/** Replaces the case's directory, and each random id by its number. */
const stable = (dir) => {
  const ids = [];
  const uuid = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;
  const text = (value) =>
    value.replaceAll(dir, "<dir>").replace(uuid, (id) => {
      if (!ids.includes(id)) ids.push(id);
      return `<id ${ids.indexOf(id)}>`;
    });
  const walk = (value) => {
    if (typeof value === "string") return text(value);
    if (Array.isArray(value)) return value.map(walk);
    if (value === null || typeof value !== "object") return value;
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, walk(item)]));
  };
  return walk;
};

const summary = (event) => {
  const part = Object.values(event).find((value) => typeof value?.status === "string");
  const status = event.type === "turn.terminal" ? event.status : part?.status;
  const phase = event.providerSession?.startupPhase;
  return [event.type, part?.type, status, phase].filter(Boolean).join(" ");
};

/**
 * While a CLI is replaced, `launch` shows until `resume` does, but only if the
 * old one is gone by then. That is a race, so it is left out.
 */
const settled = (events) =>
  events.filter((event, at) => !(event.endsWith(" launch") && events[at + 1]?.endsWith(" resume")));

const run = (scenario, dir) =>
  Effect.gen(function* () {
    const settings = Schema.decodeSync(ClaudeSettings)({ binaryPath: fake, ...scenario.settings });
    const environment = yield* Home.mergeClaudeProcessEnvironment(settings, undefined, {
      PATH: process.env.PATH,
      HOME: path.join(dir, "home"),
      TALIA_FAKE_DIR: dir,
      ...scenario.environment,
    }).pipe(Effect.flatMap((merged) => Home.makeClaudeEnvironment(settings, merged)));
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
    });
    const policy = (part) => ({ cwd: path.join(dir, "work"), ...part });
    const selection = (part) => ({ instanceId: Adapter.CLAUDE_DEFAULT_INSTANCE_ID, ...part });
    const harness = yield* Harness.open(adapter, {
      threadId: "thread-1",
      providerSessionId: "session-1",
      modelSelection: selection(scenario.selection),
      runtimePolicy: policy(scenario.policy),
      promptSuggestions: Effect.succeed(false),
      backgroundCompaction: Effect.succeed(false),
    });
    const thread = yield* harness.ensureThread({ title: scenario.title });
    for (const step of scenario.steps) {
      const { text, ...options } = step.turn;
      const turn = yield* thread.startTurn(text, {
        ...options,
        ...(options.selection && { modelSelection: selection(options.selection) }),
        ...(options.policy && { runtimePolicy: options.policy }),
      });
      yield* turn.awaitTerminal().pipe(Effect.timeout("20 seconds"));
    }
    return settled(harness.events().map(summary));
  }).pipe(
    Effect.scoped,
    Effect.provideService(HostProcess.HomeDirectory, path.join(dir, "home")),
    Effect.provide(runner),
    Effect.provide(Harness.testLayer({ cwd: dir })),
    Effect.runPromiseExit,
  );

const only = process.argv.slice(2);
const recorded = [];
for (const scenario of scenarios) {
  if (only.length > 0 && !only.includes(scenario.name)) continue;
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "talia-turns-")));
  try {
    for (const name of ["home", "work", "attachments"]) fs.mkdirSync(path.join(dir, name));
    for (const [name, content] of Object.entries(scenario.files ?? {})) {
      fs.mkdirSync(path.dirname(path.join(dir, name)), { recursive: true });
      fs.writeFileSync(path.join(dir, name), content);
    }
    fs.writeFileSync(path.join(dir, "play.json"), JSON.stringify(scenario.play));
    const exit = await run(scenario, dir);
    if (Exit.isFailure(exit)) throw new Error(`${scenario.name}: ${exit.cause}`);
    const runs = [];
    for (let at = 0; fs.existsSync(path.join(dir, `run-${at}.json`)); at += 1) {
      const { env, ...rest } = JSON.parse(fs.readFileSync(path.join(dir, `run-${at}.json`)));
      // PWD and OLDPWD come from the shell between the SDK and the CLI.
      // The marker is the spawner's own and not part of what the adapter asks for.
      for (const name of ["PATH", "PWD", "OLDPWD", "TALIA_FAKE_DIR", "T3CODE_CLAUDE_CLI"])
        delete env[name];
      for (const line of rest.lines) if ("request_id" in line) line.request_id = "";
      const sorted = Object.fromEntries(Object.entries(env).toSorted());
      runs.push({ ...rest, env: sorted });
    }
    // The prompt ids and session id are numbered across the whole case.
    recorded.push({ ...scenario, runs: stable(dir)(runs), events: exit.value });
  } finally {
    fs.rmSync(dir, { recursive: true });
  }
}
const text = `${JSON.stringify(recorded, null, 1)}\n`;
if (only.length > 0) console.log(text);
else fs.writeFileSync(`${crate}tests/fixtures/turns.json`, text);
process.exit(0);
