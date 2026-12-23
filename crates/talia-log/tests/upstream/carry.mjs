// What the redesign makes of a usage report of Claude before it is stored
// (`ProjectionStore.carryProviderTurnContextUsage`): the function as it stands,
// over invented provider turns, into expected/carry.json. Run by record.sh.
import * as NodeFS from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { DatabaseSync } from "node:sqlite";
import { between, effect, source } from "../../../../tools/redesign-source.mjs";

const Effect = await effect("effect/Effect");

const store = source("orchestration-v2/ProjectionStore.ts");
const updatedAt = between(store, "const PROVIDER_TURN_USAGE_UPDATED_AT = `", "`;").split("`")[1];
const code = stripTypeScriptTypes(between(store, "const carryProviderTurnContextUsage = ", "const getRunCardRecords"));
const make = new Function(
  "Effect",
  "sql",
  "decodeProviderTurnPayload",
  "controlReadError",
  "PROVIDER_TURN_USAGE_UPDATED_AT",
  `${code}; return carryProviderTurnContextUsage;`,
);

const entry = (kind, tokens) => ({ kind, tokens });
const turn = (id, ordinal, usage, providerThreadId = "provider-thread:1") => ({
  id: `provider-turn:${id}`,
  providerThreadId,
  nodeId: "node:1",
  runAttemptId: "attempt:1",
  nativeTurnRef: null,
  ordinal,
  status: "running",
  startedAt: null,
  completedAt: null,
  ...(usage === null ? {} : { tokenUsage: usage }),
});
const used = (tokens, second, breakdown) => ({
  usedTokens: tokens,
  updatedAt: `2026-12-23T10:00:${String(second).padStart(2, "0")}.000Z`,
  ...(breakdown === undefined ? {} : { breakdown }),
});
const measured = [entry("system_prompt", 30), entry("mcp_tools", 5), entry("messages", 70)];
const other = [entry("skills", 9), entry("messages", 1)];

const cases = [
  { name: "the rest stays and the conversation grows", stored: [turn(1, 1, used(105, 1, measured))], incoming: turn(2, 2, used(140, 30)) },
  { name: "nothing measured before", stored: [], incoming: turn(1, 1, used(140, 30)) },
  { name: "no usage", stored: [turn(1, 1, used(105, 1, measured))], incoming: turn(2, 2, null) },
  { name: "an empty split stays", stored: [turn(1, 1, used(105, 1, measured))], incoming: turn(2, 2, used(140, 30, [])) },
  { name: "its own split", stored: [turn(1, 1, used(105, 1, other))], incoming: turn(2, 2, used(140, 30, measured)) },
  { name: "less used than the rest", stored: [turn(1, 1, used(105, 1, measured))], incoming: turn(2, 2, used(10, 30)) },
  { name: "exactly the rest", stored: [turn(1, 1, used(105, 1, measured))], incoming: turn(2, 2, used(35, 30)) },
  { name: "the newest report counts", stored: [turn(1, 1, used(105, 9, other)), turn(2, 2, used(105, 2, measured))], incoming: turn(3, 3, used(140, 30)) },
  { name: "the newest report has none", stored: [turn(1, 1, used(105, 1, measured)), turn(2, 2, used(105, 9))], incoming: turn(3, 3, used(140, 30)) },
  { name: "the higher ordinal of two at one time", stored: [turn(1, 1, used(105, 1, other)), turn(2, 2, used(105, 1, measured))], incoming: turn(3, 3, used(140, 30)) },
  { name: "another provider thread's", stored: [turn(1, 1, used(105, 1, measured), "provider-thread:2")], incoming: turn(2, 2, used(140, 30)) },
];

const recorded = [];
for (const { name, stored, incoming } of cases) {
  const db = new DatabaseSync(":memory:");
  db.exec(`CREATE TABLE orchestration_v2_projection_provider_turns
    (thread_id TEXT, provider_thread_id TEXT, ordinal INTEGER, payload_json TEXT)`);
  for (const row of stored) {
    db.prepare("INSERT INTO orchestration_v2_projection_provider_turns VALUES (?, ?, ?, ?)").run(
      "thread:a",
      row.providerThreadId,
      row.ordinal,
      JSON.stringify(row),
    );
  }
  const sql = (strings, ...values) =>
    Effect.sync(() => {
      const bound = [];
      const text = strings.reduce((out, part, index) => {
        if (index === 0) return part;
        const value = values[index - 1];
        if (value?.literal !== undefined) return out + value.literal + part;
        bound.push(value);
        return `${out}?${part}`;
      }, "");
      return db.prepare(text).all(...bound);
    });
  sql.literal = (literal) => ({ literal });
  const carry = make(Effect, sql, (json) => Effect.succeed(JSON.parse(json)), () => (cause) => cause, updatedAt);
  const written = await Effect.runPromise(carry("thread:a", incoming));
  recorded.push({ name, stored, incoming, written });
}
NodeFS.writeFileSync(new URL("./expected/carry.json", import.meta.url), `${JSON.stringify(recorded, null, 1)}\n`);
