// What upstream makes of the made-up machines of `discovery/cases.json`:
// `resolveBoundEndpoints` (`environment/DirectEndpoints.ts`) and the whole of
// `RemoteOpenTargets.ts`, with a scripted tailscale and no network. Started by
// discovery.sh.
import * as NodeFS from "node:fs";
import { createRequire } from "node:module";
import * as NodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = NodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const requireFromServer = createRequire(NodePath.join(upstream, "apps/server/package.json"));
const pkg = (name) => import(pathToFileURL(requireFromServer.resolve(name)).href);
const file = (relative) => import(pathToFileURL(NodePath.join(upstream, relative)).href);

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const Sink = await pkg("effect/Sink");
const Stream = await pkg("effect/Stream");
const { ChildProcess, ChildProcessSpawner } = await pkg("effect/process");
const HostProcess = await file("packages/shared/src/HostProcess.ts");
const NetService = await file("packages/shared/src/Net.ts");
const ProcessRunner = await file("apps/server/src/processRunner.ts");
const Direct = await file("apps/server/src/environment/DirectEndpoints.ts");
const Remote = await file("apps/server/src/environment/RemoteOpenTargets.ts");

const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "discovery/cases.json"), "utf8"));

const direct = cases.direct.map(({ name, isolatedBridges, host, ...input }) => ({
  name,
  endpoints: Direct.resolveBoundEndpoints({
    ...input,
    host: host ?? undefined,
    isolatedBridges: new Set(isolatedBridges),
  }),
}));

const { ExitCode, ProcessId, makeHandle, make: makeSpawner, ChildProcessSpawner: Spawner } =
  await pkg("effect/process/ChildProcessSpawner");

// `tailscale` as scripted: what it prints, or a failure.
const fakeSpawner = (input) =>
  Layer.succeed(
    Spawner,
    makeSpawner((command) => {
      const args = ChildProcess.isStandardCommand(command) ? command.args : [];
      const text = args[0] === "debug" ? input.prefs : input.status;
      const exit = Effect.succeed(ExitCode(text === null ? 1 : 0));
      return Effect.succeed(
        makeHandle({
          pid: ProcessId(1),
          exitCode: exit,
          exitStatus: Effect.map(exit, (code) => ({ _tag: "Exited", code })),
          isRunning: Effect.succeed(false),
          kill: () => Effect.void,
          unref: Effect.succeed(Effect.void),
          stdin: Sink.drain,
          stdout: Stream.make(new TextEncoder().encode(text ?? "")),
          stderr: Stream.empty,
          all: Stream.empty,
          getInputFd: () => Sink.drain,
          getOutputFd: () => Stream.empty,
        }),
      );
    }),
  );

const net = (listening) =>
  Layer.succeed(NetService.NetService, {
    canListenOnHost: () => Effect.succeed(true),
    probeListenOnHost: () => Effect.succeed(true),
    isPortAvailableOnLoopback: () => Effect.succeed(true),
    hasListenerOnHost: (_port, host) => Effect.succeed(listening.includes(host)),
    reserveLoopbackPort: () => Effect.succeed(40_000),
    findAvailablePort: (preferred) => Effect.succeed(preferred),
  });

const remote = [];
for (const input of cases.remote) {
  const targets = await Effect.runPromise(
    Effect.flatMap(Remote.RemoteOpenTargets, (service) => service.resolveTargets()).pipe(
      Effect.provide(
        Remote.layer.pipe(
          Layer.provide(fakeSpawner(input)),
          Layer.provide(net(input.listening)),
          Layer.provide(
            Layer.succeed(ProcessRunner.ProcessRunner, {
              run: () =>
                Effect.succeed({ code: 0, stdout: `${input.localHostName}\n`, stderr: "" }),
            }),
          ),
        ),
      ),
      Effect.provideService(HostProcess.Platform, input.platform),
      Effect.provideService(HostProcess.Hostname, input.hostname),
      Effect.provideService(HostProcess.Username, input.username),
      Effect.provideService(HostProcess.Addresses, Effect.succeed(new Set(input.addresses))),
      Effect.provideService(HostProcess.TunnelAddresses, Effect.succeed(new Set(input.tunnel))),
      Effect.scoped,
    ),
  );
  remote.push({ name: input.name, targets });
}

const out = NodePath.join(here, "expected/discovery.json");
NodeFS.writeFileSync(out, `${JSON.stringify({ direct, remote }, null, 1)}\n`);
