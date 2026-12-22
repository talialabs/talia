// What upstream's `ProcessDiagnostics.signal` answers to each request it
// refuses, and to one it carries out. Its telemetry is stood in for and
// `process.kill` is replaced: nothing is signaled. Run through regenerate.sh,
// which feeds it to Node in upstream's server package; the argument is the file
// to write. The server is written down as process 100.
import { writeFileSync } from "node:fs";

import * as Contracts from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

const Diagnostics = await import(`${process.cwd()}/src/diagnostics/ProcessDiagnostics.ts`);
const Telemetry = await import(`${process.cwd()}/src/resourceTelemetry/ResourceTelemetry.ts`);

const SERVER = 100;
// When the made-up /proc of tests/it says its processes started.
const START = 1_767_322_810_000;
const child = { identity: { pid: 101, startTimeMs: START }, category: "server-child" };

const run = async ({ input, readable = true, kill }) => {
  const snapshot = Effect.succeed({ processes: [child] });
  const telemetry = {
    refresh: readable ? snapshot : Effect.fail(new Error("unreadable")),
    latest: snapshot,
  };
  const asked = [];
  process.kill = (pid, signal) => {
    asked.push([pid, signal]);
    if (kill === "fails") throw Object.assign(new Error("kill ESRCH"), { code: "ESRCH" });
    return true;
  };
  const answer = await Effect.runPromise(
    Diagnostics.make().pipe(
      Effect.flatMap((diagnostics) => diagnostics.signal(input)),
      Effect.provideService(Telemetry.ResourceTelemetry, telemetry),
    ),
  );
  const codec = Schema.toCodecJson(Contracts.ServerSignalProcessResult);
  const encoded = Schema.encodeUnknownSync(codec)(answer);
  return { input, readable, kill: kill ?? "works", asked, answer: encoded };
};

const request = (pid, startTimeMs = START, signal = "SIGINT") => ({ pid, startTimeMs, signal });
const own = await run({ input: request(process.pid) });
own.input.pid = SERVER;
own.answer.pid = SERVER;
const cases = [
  own,
  await run({ input: request(101), readable: false }),
  await run({ input: request(7) }),
  await run({ input: request(101, START - 1000, "SIGKILL") }),
  await run({ input: request(101), kill: "fails" }),
  await run({ input: request(101, START, "SIGKILL"), kill: "fails" }),
  await run({ input: request(101) }),
  await run({ input: request(101, START, "SIGKILL") }),
];
writeFileSync(process.argv[2], `${JSON.stringify(cases, null, 1)}\n`);
