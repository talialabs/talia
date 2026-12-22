// Runs upstream's DeviceService and LocalDeviceHost on the machines of
// scenarios.json, with every program and every HTTP request faked, and writes
// what each call answered. Run by regenerate.sh inside upstream's apps/server.
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as NetService from "@t3tools/shared/Net";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Cause from "effect/Cause";
import * as Layer from "effect/Layer";
import * as PubSub from "effect/PubSub";
import * as Schema from "effect/Schema";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import { HttpClient, HttpClientResponse } from "effect/http";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import * as NodeFs from "node:fs";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";
import {
  DeviceDetail,
  DeviceError,
  DeviceServiceState,
  DeviceSession,
} from "@t3tools/contracts";

const src = (name) => import(NodePath.join(process.cwd(), "src", name));
const DeviceService = await src("device/DeviceService.ts");
const LocalDeviceHost = await src("device/LocalDeviceHost.ts");
const ServerSettings = await src("serverSettings.ts");
const ServerConfig = await src("config.ts");
const ProcessRunner = await src("processRunner.ts");

const [output, scenarioFile] = process.argv.slice(2);
const scenarios = JSON.parse(NodeFs.readFileSync(scenarioFile, "utf8"));

const encode = (schema) => Schema.encodeSync(Schema.toCodecJson(schema));
const encodeState = encode(DeviceServiceState);
const encodeSession = encode(DeviceSession);
const encodeDetail = encode(DeviceDetail);
const encodeError = encode(DeviceError);

// Times are the only thing that differs between two runs.
const timeless = (value) =>
  JSON.parse(
    JSON.stringify(value, (key, entry) =>
      key === "openedAt" || key === "readAt" ? "<time>" : entry,
    ),
  );

const tools = [
  ["expo-device-hub", "0.26.1", "dist/server/cli.mjs"],
  ["agent-device", "0.22.0", "bin/agent-device.mjs"],
];

function machine(scenario) {
  const base = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "devices-"));
  const bin = NodePath.join(base, "bin");
  NodeFs.mkdirSync(bin, { recursive: true });
  const program = (directory, name) => {
    NodeFs.mkdirSync(directory, { recursive: true });
    NodeFs.writeFileSync(NodePath.join(directory, name), "#!/bin/sh\n", { mode: 0o755 });
  };
  program(bin, "node");
  for (const name of Object.keys(scenario.programs)) {
    if (name === "xcrun") program(bin, name);
  }
  const environment = { HOME: NodePath.join(base, "home"), PATH: bin };
  if (scenario.sdk) {
    const sdk = NodePath.join(base, "sdk");
    program(NodePath.join(sdk, "platform-tools"), "adb");
    program(NodePath.join(sdk, "emulator"), "emulator");
    environment.ANDROID_HOME = sdk;
  }
  if (scenario.tools) {
    for (const [name, version, entry] of tools) {
      const install = NodePath.join(base, "tools", name, version);
      const entryPath = NodePath.join(install, "node_modules", name, entry);
      NodeFs.mkdirSync(NodePath.dirname(entryPath), { recursive: true });
      NodeFs.writeFileSync(entryPath, "");
      NodeFs.writeFileSync(NodePath.join(install, ".install-complete"), version);
    }
  }
  return { base, environment };
}

const answer = (scenario, commands, input) => {
  let name = NodePath.basename(input.command);
  const args = [...input.args];
  // The server's own Node runs the maintenance and encoder scripts.
  if (input.args[0] === "-e") {
    return {
      code: 0,
      stdout: input.args[1].includes("-encoders") ? " V....D libx264\n" : "",
      stderr: "",
    };
  }
  const line = args.join(" ");
  commands.push(`${name} ${line}`);
  const found = scenario.programs[name]?.[line];
  if (!found) return { code: 1, stdout: "", stderr: "" };
  return { code: found.code ?? 0, stdout: found.stdout ?? "", stderr: found.stderr ?? "" };
};

const run = Effect.fnUntraced(function* (name, scenario, base) {
  const commands = [];
  const requests = [];
  const host = yield* LocalDeviceHost.make().pipe(
    Effect.provide(Layer.mergeAll(ServerConfig.layerTest(base, base), NetService.layer)),
    Effect.provideService(
      ChildProcessSpawner.ChildProcessSpawner,
      ChildProcessSpawner.make(() =>
        Effect.succeed(
          ChildProcessSpawner.makeHandle({
            pid: ChildProcessSpawner.ProcessId(2147480000),
            stdout: Stream.empty,
            stderr: Stream.empty,
            all: Stream.encodeText(Stream.make("  Local: http://localhost/?token=hub-token\n")),
            exitCode: Effect.never,
            exitStatus: Effect.never,
            isRunning: Effect.succeed(true),
            kill: () => Effect.void,
            stdin: Sink.drain,
            getInputFd: () => Sink.drain,
            getOutputFd: () => Stream.empty,
            unref: Effect.succeed(Effect.void),
          }),
        ),
      ),
    ),
    Effect.provideService(ProcessRunner.ProcessRunner, {
      run: (input) =>
        Effect.sync(() => {
          const ran = answer(scenario, commands, input);
          return {
            code: ChildProcessSpawner.ExitCode(ran.code),
            stdout: ran.stdout,
            stderr: ran.stderr,
            timedOut: false,
            stdoutTruncated: false,
            stderrTruncated: false,
            stdoutInvalidUtf8: false,
            stderrInvalidUtf8: false,
          };
        }),
    }),
    Effect.provideService(
      HttpClient.HttpClient,
      HttpClient.make((request) =>
        Effect.sync(() => {
          const url = new URL(request.url);
          const key = `${request.method} ${url.pathname}`;
          if (url.pathname !== "/readyz") {
            const body =
              request.body._tag === "Uint8Array"
                ? ` ${new TextDecoder().decode(request.body.body)}`
                : "";
            requests.push(`${key}${url.search}${body}`);
          }
          const found = url.pathname === "/readyz" ? { body: "ok" } : scenario.hub[key];
          return HttpClientResponse.fromWeb(
            request,
            new Response(
              typeof found?.body === "string" ? found.body : JSON.stringify(found?.body ?? {}),
              { status: found ? (found.status ?? 200) : 404 },
            ),
          );
        }),
      ),
    ),
  );
  const settings = yield* ServerSettings.ServerSettingsService.pipe(
    Effect.provide(ServerSettings.layerTest(scenario.settings)),
  );
  const service = yield* DeviceService.makeWithHosts(
    new Map([["local", host]]),
    undefined,
    undefined,
    () => Effect.void,
  ).pipe(
    Effect.provide(NodeCrypto.layer),
    Effect.provideService(ServerSettings.ServerSettingsService, settings),
  );
  const subscription = yield* service.subscribe;

  // What `ws.ts` does with each request.
  const calls = {
    state: () => service.state.pipe(Effect.map(encodeState)),
    "device.list": (input) =>
      (input.inspectOnly && !input.updateTool
        ? service.inspect
        : input.updateTool
          ? service.updateTool(input.updateTool)
          : input.retryHostId
            ? service.retryHost(input.retryHostId)
            : service.list
      ).pipe(Effect.map(encodeState)),
    "device.configure": (input) => service.configure(input).pipe(Effect.map(encodeState)),
    "device.open": (input) => service.open(input, {}).pipe(Effect.map(encodeSession)),
    "device.close": (input) => service.close(input).pipe(Effect.as(null)),
    "device.shutdown": (input) => service.shutdown(input).pipe(Effect.as(null)),
    "device.detail": (input) => service.detail(input).pipe(Effect.map(encodeDetail)),
    "device.action": (input) => service.action(input).pipe(Effect.map(encodeDetail)),
  };

  const results = [];
  for (const { method, input } of scenario.calls) {
    commands.length = 0;
    requests.length = 0;
    const exit = yield* Effect.exit(calls[method](input));
    const result = Exit.isSuccess(exit)
      ? { ok: exit.value }
      : (() => {
          const error = Cause.squash(exit.cause);
          try {
            return { error: encodeError(error) };
          } catch {
            return { die: String(error?.message ?? error) };
          }
        })();
    const published = yield* PubSub.takeUpTo(subscription, 1000);
    results.push(
      timeless({
        method,
        input,
        ...result,
        // Programs and requests of one call run at once, in no fixed order.
        commands: [...commands].sort(),
        requests: [...requests].sort(),
        published: published.map(encodeState),
      }),
    );
  }
  return results;
});

const program = Effect.gen(function* () {
  const recorded = {};
  for (const [name, scenario] of Object.entries(scenarios)) {
    const { base, environment } = machine(scenario);
    // Read by the host whenever it is asked, not only when it is made.
    recorded[name] = yield* run(name, scenario, base).pipe(
      Effect.provideService(HostProcess.Environment, environment),
      Effect.provideService(HostProcess.IsExecutable, false),
      Effect.provideService(HostProcess.Platform, scenario.os),
      Effect.scoped,
    );
    NodeFs.rmSync(base, { recursive: true, force: true });
  }
  return recorded;
});

const recorded = await Effect.runPromise(program.pipe(Effect.provide(NodeServices.layer)));
NodeFs.writeFileSync(output, `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);
