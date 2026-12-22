// Records which runs upstream takes out of a conversation that its agent
// rewound, into rewind.json. The function is not exported, so its source is cut
// out of ProviderEventIngestor.ts and run as it is. Run by record.sh.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const source = readFileSync("src/orchestration-v2/ProviderEventIngestor.ts", "utf8");
const from = source.indexOf("const CONVERSATION_RUN_STATUSES");
const to = source.indexOf("export interface ProviderEventIngestInput");
assert(from >= 0 && to > from, "upstream's function moved");
const script = stripTypeScriptTypes(source.slice(from, to));
const runsOffNativeBranch = new Function(`${script}\nreturn runsOffNativeBranch;`)();

let state = 20261222;
const below = (limit) => {
  state = (state * 48271) % 2147483647;
  return state % limit;
};
const pick = (list) => list[below(list.length)];

const STATUSES = ["completed", "completed", "completed", "interrupted", "failed", "running", "queued", "rolled_back", "cancelled"];
const cases = [];
for (let index = 0; index < 300; index += 1) {
  const runs = [];
  const attempts = [];
  const turns = [];
  const natives = [];
  const count = below(6);
  for (let ordinal = 1; ordinal <= count; ordinal += 1) {
    const attempt = below(12) === 0 ? null : `attempt-${ordinal}`;
    // [id, ordinal, on the rewound provider thread, status, active attempt]
    runs.push([`run-${ordinal}`, ordinal, below(8) !== 0, pick(STATUSES), attempt]);
    if (attempt === null || below(12) === 0) continue;
    const turn = `turn-${ordinal}`;
    const native = below(5) === 0 ? null : `e${ordinal}`;
    // [id, provider turn]
    attempts.push([attempt, below(3) === 0 ? null : turn]);
    // [id, attempt, native id, strength]; an id without a reference is null.
    const strength = native === null && below(2) === 0 ? null : pick(["strong", "strong", "strong", "strong", "weak"]);
    if (below(10) !== 0) turns.push([turn, below(4) === 0 ? null : attempt, native, strength]);
    // An earlier turn of the same attempt, which a list scan finds first.
    if (below(8) === 0) turns.unshift([`${turn}-first`, attempt, `${native}-first`, "strong"]);
    if (native !== null) natives.push(below(8) === 0 ? `${native}-first` : native);
  }
  const retained = natives.filter(() => below(2) === 0);
  const reporting = below(3) === 0 || runs.length === 0 ? null : pick(runs)[0];
  const projection = {
    runs: runs.map(([id, ordinal, here, status, activeAttemptId]) => ({
      id,
      ordinal,
      providerThreadId: here ? "rewound" : "other",
      status,
      activeAttemptId,
    })),
    attempts: attempts.map(([id, providerTurnId]) => ({ id, providerTurnId })),
    providerTurns: turns.map(([id, runAttemptId, nativeId, strength]) => ({
      id,
      runAttemptId,
      nativeTurnRef: strength === null ? null : { nativeId, strength },
    })),
  };
  const gone = runsOffNativeBranch({
    projection,
    providerThreadId: "rewound",
    retainedNativeTurnIds: new Set(retained),
    reportingRunId: reporting ?? undefined,
  }).map((run) => run.id);
  cases.push({ runs, attempts, turns, retained, reporting, gone });
}
writeFileSync(process.env.TALIA_OUT, `[\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`);
