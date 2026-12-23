// Which Forgejo or Gitea server upstream shows, and which one publishing asks:
// upstream's discovery and `ForgejoCli.resolveRepository` over the same set-ups
// of `fj` and `gt`. Programs and the server are answered by this script; keys
// and accounts are invented.

import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { file, pkg, writeExpected } from "./lib.mjs";

const Effect = await pkg("effect/Effect");
const Layer = await pkg("effect/Layer");
const ManagedRuntime = await pkg("effect/ManagedRuntime");
const ConfigProvider = await pkg("effect/ConfigProvider");
const Option = await pkg("effect/Option");
const { HttpClient, HttpClientResponse } = await pkg("effect/http");
const NodeServices = await pkg("@effect/platform-node/NodeServices");
const Spawner = await pkg("effect/process/ChildProcessSpawner");
const HostProcess = await file("packages/shared/src/HostProcess.ts");

const Contracts = await file("packages/contracts/src/index.ts");
const forgejo = "packages/source-control-forgejo/src/server";
const Cli = await file(`${forgejo}/ForgejoCli.ts`);
const Provider = await file(`${forgejo}/ForgejoSourceControlProvider.ts`);
const Core = await file("packages/source-control-core/src/server/discovery.ts");
const TestHost = await file("packages/source-control-testing/src/TestSourceControlHost.ts");
const Host = await file("packages/source-control-core/src/server/SourceControlHost.ts");

const A = "a.example.test";
const B = "b.example.test";
const gtOn = (host, user, over = {}) => ({ host: `https://${host}`, user, active: true, verified: true, ...over });
const keys = (...hosts) => ({
  hosts: Object.fromEntries(hosts.map((host) => [host, { type: "Application", token: "invented" }])),
});
const remote = `http://${A}/someone/app.git`;

const CASES = [
  { name: "gt on one server", gt: [gtOn(A, "octo")], asked: ["made", "octo/made", `https://${A}/octo/made`] },
  { name: "gt on two, the default second", gt: [gtOn(A, "octo"), gtOn(B, "bee")], defaultHost: `https://${B}`, asked: ["made", `https://${A}/octo/made`] },
  { name: "gt on two, no default", gt: [gtOn(A, "octo"), gtOn(B, "bee")], defaultHost: "", asked: ["made"] },
  { name: "gt on one, too slow to verify", gt: [gtOn(A, "octo")], slow: true, asked: ["made"] },
  { name: "gt on two, too slow to verify", gt: [gtOn(A, "octo"), gtOn(B, "bee")], defaultHost: `https://${B}`, slow: true, asked: ["made"] },
  { name: "gt under a path with a port", gt: [gtOn(`${A}:3000/forge`, "octo")], asked: ["made", `https://${A}:3000/forge/octo/made`] },
  { name: "fj only", fj: keys(A), remote, account: "octo", asked: ["made", "octo/made"] },
  { name: "fj only, no remote", fj: keys(A), account: "octo", asked: ["made"] },
  { name: "fj on one, gt on another", fj: keys(A), remote, account: "octo", gt: [gtOn(B, "bee")], asked: ["made"] },
  { name: "fj that reaches no server", fj: keys(A), remote, unreachable: true, asked: ["made"] },
  { name: "fj that is refused", fj: keys(A), remote, refused: true, asked: ["made"] },
  { name: "fj whose keys cannot be read", fj: "{", asked: ["made"] },
  { name: "fj without a login, gt with one", fj: keys(), gt: [gtOn(B, "bee")], asked: ["made"] },
];

const ran = (stdout = "", exit = 0, stderr = "") => ({
  exitCode: Spawner.ExitCode(exit),
  stdout,
  stderr,
  stdoutTruncated: false,
  stderrTruncated: false,
});

function answers(test, { command, args }) {
  const line = args.join(" ");
  if (command === "git") return test.remote ? ran(`${test.remote}\n`) : ran("", 2, "error: No such remote 'origin'\n");
  if (line === "version") return ran(`${command} 2.0.0\n`);
  if (command === "fj") {
    if (line === "auth list") return ran("No logins.\n");
    if (test.unreachable) return ran("", 1, "Error: error sending request for url (http://a.example.test/)\n");
    if (test.refused) return ran("", 1, "Error: 401\n");
    return ran("signed in\n");
  }
  if (line === "config get default_host") return ran(`${test.defaultHost ?? ""}\n`);
  if (line.startsWith("auth status")) {
    if (test.slow && line.includes("--verify")) return ran("", 1, "context deadline exceeded\n");
    return ran(JSON.stringify(test.gt ?? []));
  }
  throw new Error(`no answer for ${command} ${line}`);
}

const recorded = [];
for (const test of CASES) {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "choose-forgejo-"));
  const bin = NodePath.join(root, "bin");
  NodeFS.mkdirSync(bin);
  for (const tool of [...(test.fj === undefined ? [] : ["fj"]), ...(test.gt ? ["gt"] : [])])
    NodeFS.writeFileSync(NodePath.join(bin, tool), "#!/bin/sh\n", { mode: 0o755 });
  if (test.fj !== undefined) {
    const folder = NodePath.join(root, ".local/share/forgejo-cli");
    NodeFS.mkdirSync(folder, { recursive: true });
    NodeFS.writeFileSync(NodePath.join(folder, "keys.json"), typeof test.fj === "string" ? test.fj : JSON.stringify(test.fj));
  }
  // The real runner fails a program that exits non-zero unless told not to.
  const run = (input) =>
    Effect.suspend(() => {
      const done = answers(test, input);
      return done.exitCode !== 0 && !input.allowNonZeroExit
        ? Effect.fail(
            new Contracts.VcsProcessExitError({
              operation: input.operation,
              command: input.command,
              cwd: input.cwd,
              exitCode: done.exitCode,
              detail: done.stderr,
            }),
          )
        : Effect.succeed(done);
    });
  const http = Layer.succeed(
    HttpClient.HttpClient,
    HttpClient.make((request) =>
      Effect.succeed(
        HttpClientResponse.fromWeb(request, new Response(JSON.stringify({ login: test.account ?? "octo" }), { status: 200 })),
      ),
    ),
  );
  const host = TestHost.layer({ process: { run } });
  const cli = Cli.layer.pipe(
    Layer.provide(host),
    Layer.provide(http),
    Layer.provide(NodeServices.layer),
    Layer.provide(ConfigProvider.layer(ConfigProvider.fromEnv({ env: {} }))),
  );
  const runtime = ManagedRuntime.make(Layer.mergeAll(cli, host, NodeServices.layer));
  const around = (effect) =>
    effect.pipe(
      Effect.provideService(HostProcess.HomeDirectory, root),
      Effect.provideService(HostProcess.Environment, { PATH: bin, HOME: root }),
      Effect.provideService(HostProcess.Platform, "linux"),
    );
  const shown = await runtime.runPromise(
    around(
      Effect.gen(function* () {
        const spec = yield* Provider.makeDiscovery;
        const host = yield* Host.SourceControlHost;
        return yield* Core.probeSourceControlProvider({ spec, process: host.process, cwd: root });
      }),
    ),
  );
  const asked = [];
  for (const repository of test.asked) {
    const target = await runtime.runPromise(
      around(
        Effect.flatMap(Cli.ForgejoCli, (cli) => cli.resolveRepository({ cwd: root, repository })),
      ).pipe(
        Effect.match({
          onSuccess: ({ baseUrl, repository: path }) => ({ baseUrl, repository: path }),
          onFailure: (error) => ({ refused: error.detail }),
        }),
      ),
    );
    asked.push({ repository, target });
  }
  await runtime.dispose();
  NodeFS.rmSync(root, { recursive: true, force: true });
  const value = (option) => (Option.isSome(option) ? option.value : null);
  const auth = shown.auth;
  const discovery = {
    status: shown.status,
    auth: auth.status,
    account: value(auth.account),
    host: value(auth.host),
    detail: value(auth.detail),
  };
  recorded.push({ ...test, asked, discovery });
  console.log(test.name, JSON.stringify(discovery), asked.map((one) => `${one.repository} -> ${one.target.baseUrl ?? one.target.refused}`).join("; "));
}
writeExpected("choose_forgejo", recorded);
