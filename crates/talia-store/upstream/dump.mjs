// A database as text, comparable between upstream's and talia's: the schema in
// creation order, the ledger, every row as SQL literals and the words in the
// search indexes. tests/it/dump.rs writes the same.
import * as NodeSqlite from "node:sqlite";

const SEARCH = ["orchestration_v2_message_search", "orchestration_v2_message_cjk_search"];
const name = (text) => `"${text.replaceAll('"', '""')}"`;

export const dump = (filename) => {
  const db = new NodeSqlite.DatabaseSync(filename);
  try {
    const schema = db
      .prepare("SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY rowid")
      .all()
      .map((row) => [row.type, row.name, row.tbl_name, row.sql]);

    const tables = {};
    const names = schema
      .filter(([type, table, , sql]) => type === "table" && !/^CREATE VIRTUAL/i.test(sql))
      .map(([, table]) => table)
      .filter((table) => table !== "effect_sql_migrations")
      .filter((table) => !SEARCH.some((index) => table.startsWith(`${index}_`)))
      .sort();
    for (const table of names) {
      const columns = db
        .prepare("SELECT name FROM pragma_table_info(?)")
        .all(table)
        .map((column) => column.name);
      const select = (first) =>
        `SELECT ${[...first, ...columns].map((c, i) => `quote(${name(c)}) AS c${i}`).join(", ")} FROM ${name(table)}`;
      let statement;
      try {
        statement = db.prepare(`${select(["rowid"])} ORDER BY rowid`);
      } catch {
        statement = db.prepare(select([]));
      }
      const rows = statement.all().map((row) => Object.values(row).join("|"));
      // Written from the clock when the table is made.
      const clock = table === "orchestration_v2_projection_metadata";
      if (rows.length > 0) {
        tables[table] = clock
          ? rows.map((row) => row.replace(/'\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z'/, "'now'"))
          : rows;
      }
    }

    const ledger = schema.some(([, table]) => table === "effect_sql_migrations")
      ? db
          .prepare("SELECT migration_id, name FROM effect_sql_migrations ORDER BY migration_id")
          .all()
          .map((row) => `${row.migration_id} ${row.name}`)
      : [];

    const search = {};
    for (const index of SEARCH) {
      if (!schema.some(([, table]) => table === index)) continue;
      db.exec(`CREATE VIRTUAL TABLE temp.vocabulary USING fts5vocab(main, ${index}, instance)`);
      const rows = db
        .prepare(
          "SELECT quote(term) || ' ' || doc || ' ' || \"offset\" AS word FROM temp.vocabulary ORDER BY term, doc, \"offset\"",
        )
        .all()
        .map((row) => row.word);
      db.exec("DROP TABLE temp.vocabulary");
      if (rows.length > 0) search[index] = rows;
    }
    return { schema, tables, ledger, search };
  } finally {
    db.close();
  }
};
