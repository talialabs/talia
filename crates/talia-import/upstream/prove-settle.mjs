// What the first minutes settle by themselves in a home nobody used for ten
// days: upstream's server on the home, talia on an import of it.
//
//   scripts/heavy crates/talia-import/upstream/prove-settle target/debug/talia [--turns 3]
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";

import { SHELL, synchronized } from "../../../parity/scenarios/shared/flows.mjs";
import { onBoth } from "./both.mjs";

const DAYS = 10;
/** The first sweep, and one more a minute later. */
const SWEEPS = [15_000, 65_000];

/** Every time in the database, as if the app had been off since. */
function age(base) {
  const db = new DatabaseSync(join(base, "userdata", "statev2.sqlite"));
  const time = /\b20\d\d-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g;
  const earlier = (text) => text.replaceAll(time, (at) => new Date(Date.parse(at) - DAYS * 86_400_000).toISOString());
  const tables = db
    .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name LIKE 'orchestration_v2_%' AND sql NOT LIKE '%VIRTUAL%'")
    .all();
  db.function("earlier", { deterministic: true }, (value) => (typeof value === "string" ? earlier(value) : value));
  db.exec("PRAGMA foreign_keys = OFF; BEGIN");
  for (const { name } of tables) {
    const columns = db.prepare("SELECT name FROM pragma_table_info(?)").all(name).map((row) => row.name);
    const texts = columns.filter((column) => /_at$|_json$/.test(column));
    if (texts.length > 0) db.exec(`UPDATE ${name} SET ${texts.map((column) => `${column} = earlier(${column})`).join(", ")}`);
  }
  db.exec("COMMIT");
  db.close();
}

const firstMinutes = (sandbox, seen) => ({
  title: "the first minutes",
  async run(t) {
    await t.connect();
    for (const [index, wait] of SWEEPS.entries()) {
      await t.settle(wait);
      const shell = await t.subscribe(`shell ${index}`, "orchestration.subscribeShell", SHELL);
      await shell.waitFor(synchronized, "synchronized");
      const { snapshot } = shell.items.find((item) => item.kind === "snapshot");
      for (const thread of snapshot.threads) {
        seen[`${thread.id}, sweep ${index + 1}`] = { override: thread.settledOverride ?? null, settled: Boolean(thread.settledAt) };
      }
      await shell.close();
    }
  },
});

await onBoth({ scenario: firstMinutes, prepare: age, same: "the same threads are settled" });
