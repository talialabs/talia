// Puts a fixture's rows into a database with upstream's schema.
import { Effect, upstreamModule } from "../../talia-store/upstream/lib.mjs";

const SqlClient = await upstreamModule("node_modules/effect/dist/sql/SqlClient.js");

export const fill = (rows) =>
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    const counts = (name) => (/_(counts|buckets)$/.test(name) ? 1 : 0);
    // Triggers keep the counts; the fixture's own rows go in last and replace.
    for (const name of Object.keys(rows).sort((a, b) => counts(a) - counts(b))) {
      const [columns, ...values] = rows[name];
      const marks = columns.map(() => "?").join(", ");
      for (const row of values) {
        yield* sql.unsafe(
          `INSERT OR REPLACE INTO ${name} (${columns.join(", ")}) VALUES (${marks})`,
          row,
        );
      }
    }
  });
