// Records what upstream does with `ssh`, for tests/it/ssh.rs. record-ssh.sh
// copies this file into a private upstream checkout and runs it there: every
// `ssh` it starts is the fake below, which notes the arguments and answers.
import { it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  DeviceError,
  DeviceHostUnavailableError,
  DeviceOperationError,
} from "@t3tools/contracts";
import { SshCommandError } from "@t3tools/ssh/errors";
import { NetworkInterfaces } from "@t3tools/shared/HostProcess";
import * as Net from "@t3tools/shared/Net";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import * as HttpClient from "effect/http/HttpClient";
import * as HttpClientResponse from "effect/http/HttpClientResponse";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import * as NodeCryptoBuiltin from "node:crypto";
import * as NodeFS from "node:fs";
import * as ServerConfig from "../config.ts";
import { sshProbeFailureMessage } from "./DeviceService.ts";
import { isLocalSshDeviceHost } from "./localSshDeviceHost.ts";
import * as SshDeviceHost from "./SshDeviceHost.ts";

interface Answer {
  readonly code?: number;
  readonly stdout?: string;
  readonly stderr?: string;
}

interface Call {
  readonly args: ReadonlyArray<string>;
  readonly mode?: string;
  readonly owner?: string;
}

const probeAnswer = {
  nodePath: "/opt/homebrew/bin/node",
  platforms: [
    { platform: "ios", available: true },
    {
      platform: "android",
      available: false,
      reason:
        "Android SDK was not found. Install it with Android Studio or set ANDROID_HOME on the SSH host.",
    },
  ],
  tools: {
    hub: { requiredVersion: "0.26.1", installedVersions: ["0.26.1"], runningVersion: "0.26.1" },
    agent: { requiredVersion: "0.22.0", installedVersions: [], runningVersion: null },
  },
};

const started = {
  ...probeAnswer,
  hubPort: 41234,
  hubToken: "hub-token",
  helpers: { serveSimAxSettings: null, serveSimCli: "/h/serve-sim.js" },
};

const read = (stream: Stream.Stream<Uint8Array, unknown>) =>
  stream.pipe(
    Stream.decodeText(),
    Stream.runFold(
      () => "",
      (a, b) => a + b,
    ),
  );

const sha = (text: string) => NodeCryptoBuiltin.createHash("sha256").update(text).digest("hex");

/** An `ssh` that answers by the arguments and the script it is given. */
const fakeSsh = (calls: Call[], answer: (call: Call) => Answer) =>
  ChildProcessSpawner.make((command) =>
    Effect.gen(function* () {
      if (command._tag !== "StandardCommand") return yield* Effect.die("Unexpected command");
      const args = command.args.map(String);
      const forwarding = args.includes("-L");
      let call: Call = { args };
      const stdin = command.options.stdin;
      if (stdin && typeof stdin === "object" && "stream" in stdin && Stream.isStream(stdin.stream)) {
        const text = yield* read(stdin.stream).pipe(Effect.orDie);
        const mode = /const mode = "([^"]+)"/.exec(text)?.[1];
        const owner = /const owner = "([^"]+)"/.exec(text)?.[1];
        if (mode && owner) call = { args, mode, owner };
      }
      calls.push(call);
      const result: Answer = forwarding
        ? { stdout: "t3-device-forwards-held\n" }
        : answer(call);
      const code = ChildProcessSpawner.ExitCode(result.code ?? 0);
      return ChildProcessSpawner.makeHandle({
        pid: ChildProcessSpawner.ProcessId(123),
        stdout: Stream.make(new TextEncoder().encode(result.stdout ?? "")),
        stderr: Stream.make(new TextEncoder().encode(result.stderr ?? "")),
        all: Stream.empty,
        exitCode: forwarding ? Effect.never : Effect.succeed(code),
        exitStatus: forwarding ? Effect.never : Effect.succeed({ _tag: "Exited", code }),
        isRunning: Effect.succeed(forwarding),
        kill: () => Effect.void,
        stdin: Sink.drain,
        getInputFd: () => Sink.drain,
        getOutputFd: () => Stream.empty,
        unref: Effect.succeed(Effect.void),
      });
    }),
  );

const okHttp = HttpClient.make((request) =>
  Effect.succeed(HttpClientResponse.fromWeb(request, new Response("ok"))),
);

const config = {
  kind: "ssh",
  id: "build-mac",
  label: "Build Mac",
  target: "me@mac.example",
  port: 2222,
  identityFile: "/keys/id ed",
} as const;
const plain = { kind: "ssh", id: "other", label: "Other", target: "other.example" } as const;

const failures: ReadonlyArray<{
  readonly name: string;
  readonly first: Answer;
  readonly os?: string;
  readonly platform?: string;
}> = [
  {
    name: "host key unknown",
    first: { code: 255, stderr: "Host key verification failed.\r\n" },
  },
  {
    name: "host key changed",
    first: {
      code: 255,
      stderr:
        "@@@\n@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @\n@@@\nHost key verification failed.\n",
    },
  },
  {
    name: "auth",
    first: { code: 255, stderr: "me@mac.example: Permission denied (publickey,password).\n" },
  },
  {
    name: "too many keys",
    first: {
      code: 255,
      stderr: "Received disconnect from 10.0.0.1 port 22:2: Too many authentication failures\n",
    },
  },
  {
    name: "resolve",
    first: {
      code: 255,
      stderr: "ssh: Could not resolve hostname mac.example: Name or service not known\n",
    },
  },
  {
    name: "refused",
    first: {
      code: 255,
      stderr: "ssh: connect to host mac.example port 2222: Connection refused\n",
    },
  },
  { name: "something else from ssh", first: { code: 255, stderr: "kex_exchange broke\n" } },
  {
    name: "no node",
    first: { code: 1, stderr: "Node is missing from the non-interactive SSH PATH\n" },
  },
  {
    name: "old node",
    first: { code: 1, stderr: "Node 22.12 or newer is required on the device host.\n" },
  },
  {
    name: "no npm",
    first: { code: 1, stderr: "npm is missing from the non-interactive SSH PATH.\n" },
  },
  { name: "script failed", first: { code: 3, stderr: "secret words\n" } },
  { name: "windows cmd", first: { code: 1, stderr: "'sh' is not recognized\n" }, os: "Windows_NT" },
  { name: "windows git bash", first: { code: 9009 }, os: "%OS% :OS", platform: "win32\n" },
  { name: "not json", first: { stdout: "welcome to this host\n" } },
];

it.effect("records what upstream does with ssh", () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const home = yield* fs.makeTempDirectoryScoped();
    const layer = Layer.mergeAll(ServerConfig.layerTest(home, home), Net.layer);
    const serverConfig = yield* ServerConfig.ServerConfig.pipe(Effect.provide(layer));
    yield* fs.makeDirectory(serverConfig.stateDir, { recursive: true });
    yield* fs.writeFileString(serverConfig.environmentIdPath, "environment-for-the-record");

    const hidden = (args: ReadonlyArray<string>) =>
      args.map((arg) =>
        arg.replace(/^127\.0\.0\.1:\d+:127\.0\.0\.1:(\d+)$/, "127.0.0.1:{port}:127.0.0.1:$1"),
      );
    // The owner is a digest of the state folder, which the test cannot share.
    const scrubbed = (calls: ReadonlyArray<Call>) =>
      calls.map((call) => ({
        ...(call.mode ? { mode: call.mode } : {}),
        args: hidden(call.args).map((arg) =>
          arg.replace(/device\/hosts\/[0-9a-f]{24}/g, "device/hosts/{owner}"),
        ),
      }));

    const session = Effect.fn("record.session")(function* (
      host: typeof config | typeof plain,
      agent: boolean,
    ) {
      const calls: Call[] = [];
      const spawner = fakeSsh(calls, (call) => ({
        stdout:
          call.mode === "agent-start"
            ? JSON.stringify({ ...started, daemonPort: 41235, token: "daemon-token", entryPath: "/a.mjs" })
            : call.mode === "probe"
              ? JSON.stringify(probeAnswer)
              : call.mode === "start"
                ? JSON.stringify(started)
                : "ran",
      }));
      const statuses: unknown[] = [];
      const phases: unknown[] = [];
      let summary: unknown;
      let ran: unknown;
      yield* Effect.scoped(
        Effect.gen(function* () {
          const device = yield* SshDeviceHost.make(host, undefined, (status, detail) =>
            Effect.sync(() => {
              statuses.push({ status, ...(detail ? { detail } : {}) });
            }),
          );
          const onPhase = (phase: string, detail?: string) =>
            Effect.sync(() => {
              phases.push({ phase, ...(detail ? { detail } : {}) });
            });
          const ready = yield* device.ensureReady(onPhase);
          ran = yield* ready.run("adb", ["devices", "it's -l"]);
          if (agent) yield* device.ensureAgentReady(onPhase);
          summary = yield* device.summary;
          if (agent) yield* device.stopAgent;
        }).pipe(
          Effect.provide(layer),
          Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner),
          Effect.provideService(HttpClient.HttpClient, okHttp),
        ),
      );
      owners.push(...calls.flatMap((call) => call.owner ?? []));
      return { calls: scrubbed(calls), statuses, phases, summary, ran };
    });

    const owners: string[] = [];
    const connect = yield* session(config, false);
    const agent = yield* session(plain, true);

    // The script itself, for one owner: what talia sends must be these bytes.
    const { remoteDeviceScript } = yield* Effect.promise(() => import("./sshDeviceScript.ts"));
    const scripts = Object.fromEntries(
      (["probe", "start", "agent-start", "stop-agent", "stop"] as const).map((mode) => [
        mode,
        sha(remoteDeviceScript("0123456789abcdef01234567", mode)),
      ]),
    );
    // Which folder on the host this server's host is, and what it is a digest of.
    const owner = {
      environmentId: "environment-for-the-record",
      stateDir: serverConfig.stateDir,
      hostId: config.id,
      owner: owners.at(0),
    };

    const errors = [];
    for (const failure of failures) {
      const calls: Call[] = [];
      const spawner = fakeSsh(calls, (call) => {
        if (call.mode) return failure.first;
        return call.args.at(-1) === "process.platform"
          ? { stdout: failure.platform ?? "linux\n" }
          : { stdout: failure.os ?? "%OS% :OS" };
      });
      const error = yield* SshDeviceHost.probe(config).pipe(
        Effect.provide(layer),
        Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner),
        Effect.flip,
      );
      // What `testHost` makes of it.
      const cause = (error as { cause?: unknown }).cause;
      const ssh =
        error._tag === "DeviceHostError" &&
        (Schema.is(SshCommandError)(cause) ||
          SshDeviceHost.isSshConnectError(cause) ||
          SshDeviceHost.isSshWindowsHostError(cause));
      const wire = ssh
        ? new DeviceHostUnavailableError({
            hostId: config.id,
            hostLabel: config.label,
            reason: sshProbeFailureMessage(error as never),
            cause: error,
          })
        : new DeviceOperationError({
            operation: "probe host",
            reason: "request_failed",
            cause: error,
          });
      errors.push({
        name: failure.name,
        answer: failure.first,
        os: failure.os ?? null,
        platform: failure.platform ?? null,
        message: wire.message,
        wire: yield* Schema.encodeUnknownEffect(Schema.toCodecJson(DeviceError))(wire),
        calls: scrubbed(calls),
      });
    }

    const interfaces = {
      lo: [{ address: "127.0.0.1" }, { address: "::1" }],
      en0: [{ address: "192.168.1.20" }, { address: "fe80::1" }, { address: "2001:db8::20" }],
    };
    const locals = [];
    for (const [name, output, code] of [
      ["itself by address", "hostname 192.168.1.20\nport 22\n", 0],
      ["loopback", "hostname 127.0.1.1\nport 22\nproxyjump none\n", 0],
      ["mapped", "hostname ::ffff:192.168.1.20\nport 22\n", 0],
      ["long form", "hostname [2001:0db8:0000::0020]\nport 22\n", 0],
      ["another port", "hostname 192.168.1.20\nport 2222\n", 0],
      ["a jump", "hostname 192.168.1.20\nport 22\nproxyjump bastion\n", 0],
      ["a proxy command", "hostname 192.168.1.20\nport 22\nproxycommand nc x\n", 0],
      ["another machine", "hostname 192.168.1.21\nport 22\n", 0],
      ["its link-local address", "hostname fe80::1\nport 22\n", 0],
      ["its link-local address in full", "hostname fe80:0000::0001\nport 22\n", 0],
      ["a link-local address with its zone", "hostname fe80::1%en0\nport 22\n", 0],
      ["another link-local address", "hostname fe80::2\nport 22\n", 0],
      ["no hostname", "port 22\n", 0],
      ["ssh fails", "", 255],
    ] as const) {
      const calls: Call[] = [];
      const local = yield* isLocalSshDeviceHost(config).pipe(
        Effect.provide(layer),
        Effect.provideService(
          ChildProcessSpawner.ChildProcessSpawner,
          fakeSsh(calls, () => ({ stdout: output, code })),
        ),
        Effect.provideService(NetworkInterfaces, () => interfaces as never),
      );
      locals.push({ name, output, code, local, args: calls[0]?.args });
    }

    NodeFS.writeFileSync(
      process.env.TALIA_OUT!,
      `${JSON.stringify({ config, connect, agent, scripts, owner, errors, locals }, null, 2)}\n`,
    );
  }).pipe(Effect.scoped, Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))),
);
