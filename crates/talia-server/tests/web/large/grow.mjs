// Makes the seed of `seed.mjs` large, writing rows into its database: 60
// projects, 3,000 threads, three of them with 2,000 turns and long tool
// outputs. All text is invented. The paths are in the rows, so the folder
// cannot be moved. Claude knows the sessions of the seed's threads only: a
// message to a copy is refused by a real CLI.
//
//   node grow.mjs <folder> [--projects 60] [--threads 3000] [--long 3] [--turns 2000]
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { parseArgs } from "node:util";

const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    projects: { type: "string", default: "60" },
    threads: { type: "string", default: "3000" },
    long: { type: "string", default: "3" },
    turns: { type: "string", default: "2000" },
  },
});
const folder = resolve(positionals[0]);
const [projects, threads, longs, turns] = [values.projects, values.threads, values.long, values.turns].map(Number);
const origin = join(folder, "origin");
const env = JSON.parse(readFileSync(join(origin, "env.json"), "utf8"));
const db = new DatabaseSync(join(origin, "base", "userdata", "statev2.sqlite"));

const ADJECTIVES = "amber brisk copper dusty eager faded gentle hollow idle jagged keen lunar mellow narrow opaque pale quiet rapid silver tidy upper vivid warm yellow".split(" ");
const NOUNS = "anchor bridge cabinet dial engine ferry gasket harbor inkwell jigsaw kettle ladder meadow nozzle orchard pulley quill rudder sprocket trellis urn valve wagon yardarm".split(" ");
const VERBS = "rattles leaks drifts stalls hums jams flickers creaks tilts sticks".split(" ");
const phrase = (n) => `the ${ADJECTIVES[n % ADJECTIVES.length]} ${NOUNS[(n * 7) % NOUNS.length]} ${VERBS[(n * 3) % VERBS.length]}`;
/** Words that stand in one thread's message and in one turn of a long thread. */
const NEEDLE = "the quartz heron counts lanterns";

const columnsOf = (table) => db.prepare("SELECT name FROM pragma_table_info(?)").all(table).map((row) => row.name);
const insert = (table, row) => {
  const names = Object.keys(row);
  let statement = statements.get(table);
  if (!statement) {
    statement = db.prepare(`INSERT INTO ${table} (${names.join(", ")}) VALUES (${names.map(() => "?").join(", ")})`);
    statements.set(table, statement);
  }
  statement.run(...names.map((name) => row[name]));
};
const statements = new Map();

/** What triggers keep, and what is no row of a thread's history. */
const SKIPPED = /item_counts|ordinal_buckets|bindings|effect_outbox|_search|metadata/;
const tables = db
  .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")
  .all()
  .map((row) => row.name)
  .filter((table) => !SKIPPED.test(table) && columnsOf(table).some((column) => column === "thread_id" || column === "stream_id"));

/** The rows of one thread, without the numbers that count over all threads. */
function rowsOf(thread) {
  return tables.flatMap((table) => {
    const key = columnsOf(table).includes("thread_id") ? "thread_id" : "stream_id";
    const order = table === "orchestration_events" ? " ORDER BY sequence" : "";
    return db
      .prepare(`SELECT * FROM ${table} WHERE ${key} = ?${order}`)
      .all(thread)
      .map(({ sequence, ...row }) => ({ table, row: { ...row } }));
  });
}

// A short random id stands behind a colon; a name of 22 letters does not.
const RANDOM = /(?<=:|%3A)(?:[A-Za-z0-9_-]{22})(?=[:"\\%])|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}|(?:toolu|msg)_parity_\d+/g;
const idsOf = (text) => new Set(text.match(RANDOM));
/** A random id that is another one, of the same shape, for every `mark` of six digits. */
const marked = (id, mark) => {
  if (id.includes("_parity_")) return `${id}_${mark}`;
  const hash = createHash("sha1").update(`${id}/${mark}`);
  if (id.length === 22) return hash.digest("base64url").slice(0, 22);
  const hex = hash.digest("hex");
  return [hex.slice(0, 8), hex.slice(8, 12), id.slice(14, 18), id.slice(19, 23), hex.slice(12, 24)].join("-");
};
const escaped = (text) => text.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&");
const oneOf = (ids) => new RegExp([...ids].map(escaped).join("|") || "(?!)", "g");
const TIME = /\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g;
const shifted = (text, by) => text.replaceAll(TIME, (time) => new Date(Date.parse(time) + by).toISOString());

// ---------------------------------------------------------------- the long threads

const LONG = "parity-long";

/** Which turn each row of the long thread belongs to; 0 is the thread's own. */
function byTurn(rows) {
  const runOf = (text) => Number(/run:thread:parity-long:ordinal:(\d+)/.exec(text ?? "")?.[1] ?? 0);
  const nodes = new Map(rows.filter(({ table }) => table.endsWith("_nodes")).map(({ row }) => [row.node_id, runOf(row.run_id)]));
  const items = new Map(rows.filter(({ table }) => table.endsWith("_turn_items")).map(({ row }) => [row.turn_item_id, runOf(row.run_id)]));
  let event = 0;
  return rows.map((entry) => {
    const { table, row } = entry;
    let turn = runOf(row.run_id);
    if (table === "orchestration_events") {
      const own = runOf(row.metadata_json) || runOf(row.payload_json) || nodes.get(JSON.parse(row.payload_json).nodeId) || 0;
      // What names no run happened during the one before it.
      event = own || event;
      turn = /^(thread\.|provider-session\.|provider-thread\.)/.test(row.event_type) ? 0 : event;
    } else if (table.endsWith("_provider_turns")) turn = nodes.get(row.node_id) ?? 0;
    else if (table.endsWith("_turn_item_positions")) turn = items.get(row.turn_item_id) ?? 0;
    else if (/_(provider_threads|provider_sessions|checkpoint_scopes|threads)$/.test(table)) turn = 0;
    return { ...entry, turn };
  });
}

const ORDINALS = new Set(["ordinal", "runOrdinal", "appRunOrdinal", "ordinalWithinScope", "ordinal_within_scope", "app_run_ordinal"]);
/** Every ordinal of turn `k` becomes one of turn `m`, in columns and in the JSON. */
function renumbered(value, k, m) {
  if (Array.isArray(value)) return value.map((one) => renumbered(one, k, m));
  if (!value || typeof value !== "object") return value;
  return Object.fromEntries(
    Object.entries(value).map(([name, one]) => {
      if (name === "payload_json" || name === "metadata_json") return [name, one && JSON.stringify(renumbered(JSON.parse(one), k, m))];
      if (ORDINALS.has(name) && typeof one === "number") {
        if (one === k) return [name, m];
        if (one >= k * 1e6 && one < (k + 1) * 1e6) return [name, one + (m - k) * 1e6];
      }
      return [name, renumbered(one, k, m)];
    }),
  );
}

/** The turns are a minute apart and the last one is now, so the first ones are moved back. */
function lengthen(total) {
  let rows = byTurn(rowsOf(LONG));
  const back = -total * 60_000;
  const moved = JSON.parse(shifted(JSON.stringify(rows), back));
  for (const table of new Set(rows.map((entry) => entry.table))) {
    const key = columnsOf(table).includes("thread_id") ? "thread_id" : "stream_id";
    db.prepare(`DELETE FROM ${table} WHERE ${key} = ?`).run(LONG);
  }
  for (const { table, row } of moved) insert(table, row);
  rows = moved;
  const have = Math.max(...rows.map(({ turn }) => turn));
  const templates = [];
  for (let k = 2; k <= have; k += 1) {
    const mine = rows.filter(({ turn }) => turn === k);
    const text = JSON.stringify(mine);
    // What other turns know too is the thread's: its session, its provider thread.
    const elsewhere = idsOf(JSON.stringify(rows.filter(({ turn }) => turn !== k && turn !== 0)));
    const ids = [...idsOf(text)].filter((id) => !elsewhere.has(id));
    const said = /"text":"((?:PARITY (?:LOG|WRITE) step|hello, step) \d+)"/.exec(JSON.stringify(mine.filter(({ table }) => table.endsWith("_messages")).map(({ row }) => JSON.parse(row.payload_json))))[1];
    templates.push({ k, mine, pattern: oneOf(ids), said });
  }
  let version = db.prepare("SELECT max(stream_version) AS v FROM orchestration_events WHERE stream_id = ?").get(LONG).v;
  for (let m = have + 1; m <= total; m += 1) {
    const { k, mine, pattern, said } = templates[(m - have - 1) % templates.length];
    const mark = String(m).padStart(6, "0");
    const words = m === 37 ? NEEDLE : `step ${m}: ${phrase(m)}`;
    let text = JSON.stringify(mine.map(({ table, row }) => ({ table, row: renumbered(row, k, m) })));
    text = text
      .replaceAll(pattern, (id) => marked(id, mark))
      .replaceAll(new RegExp(`(ordinal(?::|%3A))${k}(?!\\d)`, "g"), `$1${m}`)
      .replaceAll(new RegExp(`(name(?::|%3A))${k}(?!\\d)`, "g"), `$1${m}`)
      .replaceAll(new RegExp(`(parity-(?:message|send)-long-)${k}(?!\\d)`, "g"), `$1${m}`)
      .replaceAll(said, `${said.replace(/step \d+$/, "")}${words}`);
    for (const { table, row } of JSON.parse(shifted(text, (m - k) * 60_000))) {
      if (table === "orchestration_events") row.stream_version = ++version;
      insert(table, row);
    }
    if (m % 500 === 0) console.log(`${m} of ${total} turns`);
  }
  // The thread itself knows its last turn, and was last used now.
  const now = new Date().toISOString();
  const thread = db.prepare("SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id = ?").get(LONG);
  db.prepare("UPDATE orchestration_v2_projection_threads SET updated_at = ?, payload_json = ? WHERE thread_id = ?").run(
    now,
    JSON.stringify({ ...JSON.parse(thread.payload_json), updatedAt: now }),
    LONG,
  );
  for (const table of ["orchestration_v2_projection_provider_threads"]) {
    for (const row of db.prepare(`SELECT provider_thread_id, payload_json FROM ${table} WHERE thread_id = ?`).all(LONG)) {
      const payload = JSON.stringify({ ...JSON.parse(row.payload_json), lastRunOrdinal: total });
      db.prepare(`UPDATE ${table} SET last_run_ordinal = ?, payload_json = ? WHERE provider_thread_id = ?`).run(total, payload, row.provider_thread_id);
    }
  }
}

// ---------------------------------------------------------------- projects and copies

function makeProjects() {
  const [row] = db.prepare("SELECT * FROM projection_projects").all();
  const [event] = db.prepare("SELECT * FROM orchestration_events WHERE aggregate_kind = 'project'").all();
  const ids = [row.project_id];
  for (let n = 1; n < projects; n += 1) {
    const id = `project-${String(n).padStart(3, "0")}`;
    const title = `${NOUNS[n % NOUNS.length]} ${ADJECTIVES[n % ADJECTIVES.length]} ${n}`;
    const root = join(origin, "projects", id);
    mkdirSync(root, { recursive: true });
    writeFileSync(join(root, "README.md"), `# ${title}\n`);
    for (const args of [["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "Initial commit"]]) {
      execFileSync("git", args, { cwd: root, env });
    }
    insert("projection_projects", { ...row, project_id: id, title, workspace_root: root });
    const payload = JSON.parse(event.payload_json);
    const { sequence, ...rest } = event;
    insert("orchestration_events", {
      ...rest,
      event_id: `event:${id}`,
      stream_id: id,
      command_id: `create-${id}`,
      correlation_id: `create-${id}`,
      payload_json: JSON.stringify(payload).replaceAll(row.project_id, id).replaceAll(row.workspace_root, root).replaceAll(row.title, title),
    });
    ids.push(id);
  }
  return ids;
}

/** A copy of the thread of `rows` under other ids, `age` older, with its own words. */
function copier(source, rows) {
  const text = JSON.stringify(rows);
  const pattern = oneOf(idsOf(text));
  const name = source.slice("parity-".length);
  const ours = new RegExp(`parity-((?:message-|send-|create-)?${name})`, "g");
  return ({ id, project, number, age, title, replace = [] }) => {
    const mark = String(number).padStart(6, "0");
    let copy = text
      .replaceAll(pattern, (random) => marked(random, mark))
      .replaceAll(ours, (_, rest) => (rest === name ? id : `${id}-${rest}`))
      .replaceAll("parity-project", project);
    for (const [from, to] of replace) copy = copy.replaceAll(from, to);
    for (const { table, row } of JSON.parse(shifted(copy, -age))) {
      if (table === "orchestration_v2_projection_threads") {
        row.title = title;
        row.payload_json = JSON.stringify({ ...JSON.parse(row.payload_json), title });
      }
      insert(table, row);
    }
  };
}

db.exec("PRAGMA synchronous = OFF; BEGIN");
const ids = makeProjects();
console.log(`${ids.length} projects`);
lengthen(turns);
const DAY = 86_400_000;
const long = copier(LONG, rowsOf(LONG));
for (let n = 2; n <= longs; n += 1) {
  long({ id: `long-${n}`, project: ids[n], number: 900_000 + n, age: n * DAY, title: `A very long thread ${n}` });
  console.log(`long thread ${n} of ${longs}`);
}
const talk = copier("parity-talk", rowsOf("parity-talk"));
const copies = threads - longs - 1;
for (let n = 1; n <= copies; n += 1) {
  const said = n === 1234 ? NEEDLE : phrase(n);
  talk({
    id: `copy-${String(n).padStart(5, "0")}`,
    project: ids[n % ids.length],
    number: n,
    // Spread over two months, the newest first.
    age: Math.floor((n / copies) * 60 * DAY),
    title: `${phrase(n)} (${n})`,
    replace: [["hello, what is here", `hello, why does ${said}`]],
  });
  if (n % 500 === 0) console.log(`${n} of ${copies} copies`);
}
const title = (id, text) => {
  const row = db.prepare("SELECT payload_json FROM orchestration_v2_projection_threads WHERE thread_id = ?").get(id);
  const payload = JSON.stringify({ ...JSON.parse(row.payload_json), title: text });
  db.prepare("UPDATE orchestration_v2_projection_threads SET title = ?, payload_json = ? WHERE thread_id = ?").run(text, payload, id);
};
title(LONG, "A very long thread 1");
title("parity-talk", "A short thread");
db.prepare("UPDATE orchestration_v2_projection_metadata SET last_sequence = (SELECT max(sequence) FROM orchestration_events)").run();
db.exec("COMMIT");
db.exec("PRAGMA wal_checkpoint(TRUNCATE)");
const count = (table) => db.prepare(`SELECT count(*) AS n FROM ${table}`).get().n;
console.log(
  JSON.stringify({
    projects: count("projection_projects"),
    threads: count("orchestration_v2_projection_threads"),
    turns: count("orchestration_v2_projection_runs"),
    turnItems: count("orchestration_v2_projection_turn_items"),
    events: count("orchestration_events"),
  }),
);
db.close();
