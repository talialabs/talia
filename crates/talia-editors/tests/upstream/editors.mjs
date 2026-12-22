// What upstream's launcher finds and starts on the machines of `worlds.json`
// (`process/externalLauncher.ts`). The editors are scripts in a temporary
// folder; what would be started is recorded, not started.
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const requireFromServer = createRequire(NodePath.join(upstream, "apps/server/package.json"));
const pkg = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);
const file = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);

const Effect = await pkg("effect/Effect");
const Exit = await pkg("effect/Exit");
const Cause = await pkg("effect/Cause");
const Layer = await pkg("effect/Layer");
const Schema = await pkg("effect/Schema");
const Stream = await pkg("effect/Stream");
const Sink = await pkg("effect/Sink");
const ConfigProvider = await pkg("effect/ConfigProvider");
const { ChildProcessSpawner } = await pkg("effect/process");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const ExternalLauncher = await file("apps/server/src/process/externalLauncher.ts");
const { ExternalLauncherError, LaunchEditorInput } = await file("packages/contracts/src/editor.ts");

const fill = (value, root) => JSON.parse(JSON.stringify(value).replaceAll("{root}", root));
const blank = (value, root) => JSON.parse(JSON.stringify(value).replaceAll(root, "{root}"));

function build(world, root) {
  for (const [name, content] of Object.entries(world.files)) {
    const path = NodePath.join(root, name);
    if (content === null) {
      NodeFS.mkdirSync(path, { recursive: true });
      continue;
    }
    NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
    NodeFS.writeFileSync(path, content.replaceAll("{root}", root), { mode: content.startsWith("#!") ? 0o755 : 0o644 });
  }
}

const GRAPHICAL = ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY"];

async function record(world) {
  const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "talia-editors-")));
  try {
    build(world, root);
    const home = NodePath.join(root, "home");
    const env = { PATH: NodePath.join(root, "bin"), HOME: home, ...fill(world.env, root) };
    process.chdir(root);
    // A command upstream starts without an environment of its own (`busctl`,
    // `gdbus`) is looked up in the process's: that too is the world's.
    for (const key of Object.keys(process.env)) delete process.env[key];
    Object.assign(process.env, env);
    let started = null;
    // Probes run for real; what is started detached is only noted. A file that
    // cannot run is left to the real spawner, to fail as it does.
    const noting = Layer.effect(
      ChildProcessSpawner.ChildProcessSpawner,
      Effect.map(ChildProcessSpawner.ChildProcessSpawner, (real) =>
        ChildProcessSpawner.make((command) => {
          if (!command.options.detached || NodePath.basename(command.command) === "trae" && world.platform === "linux") {
            return real.spawn(command);
          }
          const graphical = Object.fromEntries(
            GRAPHICAL.flatMap((key) => (command.options.env?.[key] === undefined ? [] : [[key, command.options.env[key]]])),
          );
          started = { command: command.command, args: command.args, env: graphical };
          return Effect.succeed(
            ChildProcessSpawner.makeHandle({
              pid: ChildProcessSpawner.ProcessId(1),
              exitCode: Effect.succeed(ChildProcessSpawner.ExitCode(0)),
              isRunning: Effect.succeed(false),
              kill: () => Effect.void,
              unref: Effect.succeed(Effect.void),
              stdin: Sink.drain,
              stdout: Stream.empty,
              stderr: Stream.empty,
              all: Stream.empty,
              getInputFd: () => Sink.drain,
              getOutputFd: () => Stream.empty,
            }),
          );
        }),
      ),
    );
    const services = noting.pipe(Layer.provideMerge(NodeServices.layer));
    const layer = ExternalLauncher.layer.pipe(
      Layer.provideMerge(services),
      Layer.provideMerge(ConfigProvider.layer(ConfigProvider.fromEnv({ env }))),
    );
    const program = Effect.gen(function* () {
      const launcher = yield* ExternalLauncher.ExternalLauncher;
      const available = yield* launcher.resolveAvailableEditors();
      const reveal = (yield* launcher.resolveFileManagerRevealKind()) ?? null;
      const launches = [];
      for (const given of world.launches) {
        const input = fill(given, root);
        started = null;
        NodeFS.rmSync(NodePath.join(root, "gdbus.log"), { force: true });
        const exit = yield* Effect.exit(launcher.launchEditor(Schema.decodeUnknownSync(LaunchEditorInput)(input)));
        const log = NodePath.join(root, "gdbus.log");
        const launch = { started };
        if (NodeFS.existsSync(log)) launch.gdbus = NodeFS.readFileSync(log, "utf8");
        if (Exit.isFailure(exit)) {
          const error = Cause.squash(exit.cause);
          launch.error = Schema.encodeUnknownSync(ExternalLauncherError)(error);
          launch.message = error.message;
        }
        launches.push(launch);
      }
      return { available, reveal, launches };
    }).pipe(
      Effect.provide(layer),
      Effect.provideService(HostProcess.Platform, world.platform),
      Effect.provideService(HostProcess.Environment, env),
      Effect.provideService(HostProcess.HomeDirectory, home),
    );
    return blank(await Effect.runPromise(program), root);
  } finally {
    process.chdir(here);
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
}

const worlds = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "worlds.json"), "utf8"));
const answers = {};
for (const world of worlds) answers[world.name] = await record(world);
NodeFS.writeFileSync(NodePath.join(here, "expected", "editors.json"), `${JSON.stringify(answers, null, 1)}\n`);
