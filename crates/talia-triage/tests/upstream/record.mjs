// Runs upstream's TriageService with a git that answers nothing, one server per
// folder of cases.json and one call per client, with a fixed clock. See
// record.sh.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import { ChildProcessSpawner } from "effect/process";
import * as Schema from "effect/Schema";
import { TestClock } from "effect/testing";

import { ServerPrepareTriageInput, ServerPrepareTriageResult } from "@t3tools/contracts";
import * as ServerConfig from "./src/config.ts";
import * as TriageService from "./src/triage/TriageService.ts";
import * as GitVcsDriver from "./src/vcs/GitVcsDriver.ts";
import * as VcsProcess from "./src/vcs/VcsProcess.ts";

const [here, tmp] = process.argv.slice(2);
const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "cases.json"), "utf8"));
const START = Date.UTC(2026, 0, 2, 3, 4, 5, 60);

const run = (base) =>
  Effect.gen(function* () {
    yield* TestClock.setTime(START);
    const git = yield* GitVcsDriver.GitVcsDriver;
    const config = yield* ServerConfig.ServerConfig;
    const triage = yield* Layer.build(TriageService.layer).pipe(
      Effect.map(Context.get(TriageService.TriageService)),
      Effect.provideService(GitVcsDriver.GitVcsDriver, {
        ...git,
        execute: () =>
          Effect.succeed({
            exitCode: ChildProcessSpawner.ExitCode(0),
            stdout: "",
            stderr: "",
            stdoutTruncated: false,
            stderrTruncated: false,
          }),
      }),
    );
    const calls = [];
    for (const client of cases.clients) {
      const input = Schema.decodeUnknownSync(ServerPrepareTriageInput)({ client });
      const result = yield* triage.prepare(input);
      const sessions = NodePath.join(config.stateDir, "triage");
      const [session] = NodeFS.readdirSync(sessions);
      const context = NodeFS.readFileSync(NodePath.join(sessions, session, "context.md"), "utf8");
      calls.push({
        session,
        stateDir: config.stateDir,
        startedFrom: context.split("\n").find((line) => line.startsWith("- Started from: ")),
        prompt: Schema.encodeSync(ServerPrepareTriageResult)(result).prompt,
      });
    }
    return calls;
  });

const out = [];
for (const folder of cases.folders) {
  const base = NodePath.join(tmp, folder);
  NodeFS.mkdirSync(base, { recursive: true });
  const layer = GitVcsDriver.layer.pipe(
    Layer.provideMerge(ServerConfig.layerTest(tmp, base)),
    Layer.provideMerge(VcsProcess.layer),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
    Layer.provideMerge(TestClock.layer()),
    Layer.provideMerge(Logger.layer([])),
  );
  const calls = await Effect.runPromise(Effect.scoped(run(base).pipe(Effect.provide(layer))));
  out.push({ folder, calls });
}
// The temporary folder differs from run to run; its own name needs no escaping.
const text = JSON.stringify(out, null, 1).replaceAll(tmp, "/ROOT");
NodeFS.writeFileSync(NodePath.join(here, "expected", "prepare.json"), `${text}\n`);
console.log(out.length, "folders");
