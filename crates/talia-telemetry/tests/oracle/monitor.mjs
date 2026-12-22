// What upstream's own resource telemetry makes of made-up readings:
// `mergeProcesses` for the live snapshot, `buildResourceTelemetryHistory` for
// the history and `ProcessResourceMonitor` for the older history call. Run
// through regenerate.sh, which feeds it to Node in upstream's server package;
// the argument is the file to write.
import { writeFileSync } from "node:fs";
import { constants, zstdCompressSync } from "node:zlib";

import * as Contracts from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

const Model = await import(`${process.cwd()}/src/resourceTelemetry/Model.ts`);
const History = await import(`${process.cwd()}/src/resourceTelemetry/ResourceTelemetryHistory.ts`);
const Legacy = await import(`${process.cwd()}/src/diagnostics/ProcessResourceMonitor.ts`);
const Telemetry = await import(`${process.cwd()}/src/resourceTelemetry/ResourceTelemetry.ts`);

const encode = (schema, value) => Schema.encodeUnknownSync(Schema.toCodecJson(schema))(value);
const SERVER = 100;
const BASE = 1_767_323_045_000;

let seed = 11;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};
const pick = (list) => list[random(list.length)];
const NAMES = [
  ["talia", "talia"],
  ["claude", "claude"],
  ["sleep", "sleep"],
  ["node", "codex"],
  ["node", "node"],
  ["Bun", "antigravity"],
  ["node", "gemini-cli"],
  ["sh", "sh"],
];

// A tree that changes: births, deaths, reused ids, counters that fall back,
// long pauses and gaps in the numbering.
const scenario = () => {
  let at = BASE + random(10_000);
  let sequence = 1 + random(5);
  const born = (pid, ppid) => {
    const [name, command] = pid === SERVER ? NAMES[0] : pick(NAMES);
    return {
      pid,
      ppid,
      startTimeMs: at - random(50_000),
      runTimeMs: random(100_000),
      name,
      command,
      status: pick(["Run", "Sleep", "Zombie"]),
      cpuPercent: random(3) === 0 ? random(20_000) / 137 : 0,
      cpuTimeMs: random(5_000),
      residentBytes: 1 + random(1_000_000_000),
      virtualBytes: random(2_000_000_000),
      ioReadBytes: random(1_000_000),
      ioWriteBytes: random(1_000_000),
      ioSemantics: "storage",
    };
  };
  let processes = [born(SERVER, 1)];
  const snapshots = [];
  const count = 3 + random(14);
  for (let n = 0; n < count; n++) {
    at += random(12) === 0 ? 30_000 + random(90_000) : random(6) === 0 ? 1 + random(20_000) : 900 + random(200);
    sequence += random(15) === 0 ? 2 : 1;
    if (random(3) === 0 && processes.length < 6) {
      const pid = 101 + random(12);
      if (!processes.some((one) => one.pid === pid)) {
        processes.push(born(pid, random(8) === 0 ? 7 : pick(processes).pid));
      }
    }
    if (random(5) === 0 && processes.length > 1) processes.splice(1 + random(processes.length - 1), 1);
    processes = processes.map((one) => ({
      ...one,
      runTimeMs: one.runTimeMs + 1_000,
      cpuTimeMs: random(20) === 0 ? random(100) : one.cpuTimeMs + random(900),
      residentBytes: Math.max(1, one.residentBytes + random(2_000_000) - 1_000_000),
      ioReadBytes: one.ioReadBytes + random(50_000),
      ioWriteBytes: one.ioWriteBytes + (random(4) === 0 ? random(70_000) : 0),
    }));
    snapshots.push({
      sequence,
      sampledAtUnixMs: at,
      collectionDurationMicros: random(9_000),
      scannedProcessCount: 300 + random(50),
      retainedProcessCount: processes.length,
      inaccessibleProcessCount: 0,
      processes: [...processes].sort((left, right) => left.pid - right.pid),
    });
  }
  return snapshots;
};

const event = (snapshot) => ({ version: 1, type: "snapshot", externalProcesses: [], ...snapshot });

const none = Option.none();
const source = (error) => ({ status: error ? "degraded" : "healthy", lastSampleAt: none, lastError: error ?? none });
const health = (error) => ({
  native: source(error),
  desktop: source(),
  sidecarVersion: none,
  sidecarPid: none,
  restartCount: 0,
  collectionDurationMicros: 5,
  scannedProcessCount: 4,
  retainedProcessCount: 3,
  inaccessibleProcessCount: 0,
});

const cases = [];
for (let n = 0; n < 30; n++) {
  const snapshots = scenario();

  let previous = new Map();
  let counters = Model.emptyTelemetryCounters();
  const live = [];
  for (const snapshot of snapshots) {
    const merged = Model.mergeProcesses({
      serverPid: SERVER,
      sidecarPid: none,
      fallbackSampledAtMs: 0,
      nativeSnapshot: Option.some(event(snapshot)),
      desktopSnapshot: none,
      electronRootPids: new Set(),
      electronRootStartTimes: new Map(),
      previous,
      counters,
      updatePrevious: true,
    });
    previous = merged.previous;
    counters = merged.counters;
    live.push({
      processes: encode(Schema.Array(Contracts.ResourceTelemetryProcess), merged.processes),
      groups: encode(Contracts.ResourceTelemetryGroups, merged.groups),
    });
  }

  const reads = [];
  const first = snapshots[0].sampledAtUnixMs;
  const last = snapshots.at(-1).sampledAtUnixMs;
  for (let m = 0; m < 3; m++) {
    const readAt = m === 0 ? last : pick(snapshots).sampledAtUnixMs + random(3_000);
    // Windows and buckets, both out of bounds too, that give a few dozen buckets at most.
    const [windowMs, bucketMs] = pick([
      [500, 1], [5_000, 1_000], [20_000, 3_000], [20_000, 1], [60_000, 10_000],
      [900_000, 60_000], [3_600_000, 300_000], [9_000_000, 5_000_000],
    ]);
    const input = { windowMs, bucketMs };
    const since = pick([undefined, last - random(4_000), readAt - random(30_000), first - 7_200_000, readAt + 1]);
    const error = random(6) === 0 ? Option.some("the readings stopped") : none;
    const history = History.buildResourceTelemetryHistory({
      readAt: DateTime.makeUnsafe(readAt),
      ...input,
      ...(since === undefined ? {} : { sinceTimestamp: since }),
      sampleIntervalMs: 1_000,
      serverPid: SERVER,
      sidecarPid: none,
      desktopSnapshot: none,
      snapshots: snapshots.map(event),
      health: health(Option.getOrUndefined(error) === undefined ? undefined : error),
    });
    const legacy = await Effect.runPromise(
      Legacy.make().pipe(
        Effect.flatMap((monitor) => monitor.readHistory(input)),
        Effect.provideService(Telemetry.ResourceTelemetry, { readHistory: () => Effect.succeed(history) }),
      ),
    );
    reads.push({
      readAt,
      ...input,
      since: since ?? null,
      error: Option.getOrNull(error),
      history: encode(Contracts.ResourceTelemetryHistory, history),
      legacy: encode(Contracts.ServerProcessResourceHistoryResult, legacy),
    });
  }
  cases.push({ snapshots, live, reads });
}

const text = JSON.stringify({ serverPid: SERVER, cases });
const params = { [constants.ZSTD_c_compressionLevel]: 19 };
writeFileSync(process.argv[2], zstdCompressSync(Buffer.from(text), { params }));
