// Makes the invented home that both apps are measured with: threads of a given length, and the project they are in.
//   node home.mjs <folder>    <folder> gets userdata/ (database, pages, settings) and project/ (a git repository)
// The same words, ids and files come out every time; only the times count back from now.
// turns.ndjson.gz holds 40 turns without a word in them: which steps an agent takes, how long each text is, how a list
// or a table lies in it. A long thread is those turns again and again, each time with other words.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";
import { gunzipSync } from "node:zlib";

import { addMedia, PICTURES, VIDEO } from "./media.mjs";

const here = dirname(fileURLToPath(import.meta.url));

/** The threads that are opened, in the order of the list: the first is the one used last. */
export const THREADS = [
  { title: "Small thread", items: 60, last: "The small thread ends here." },
  { title: "Thread of 600", items: 600, last: "The thread of 600 ends here." },
  { title: "Thread of 5000", items: 5_000, last: "The thread of 5000 ends here." },
  { title: "Thread of 30000", items: 30_000, last: "The thread of 30000 ends here." },
];
/** Of the same size as the second, but below all that talia fetches ahead from another machine: the ninth in the list with that of the warming up. */
export const NINTH = { title: "Thread in ninth place", items: 600, last: "The thread in ninth place ends here." };
/** Others that only stand in the list. */
export const MORE = 150;
/** The oldest thread, far below what the list shows: what is typed to find it, and a word that only its title has. */
export const FAR = { typed: "quartz", found: "lighthouse" };
/** In the name of one file. */
export const NEEDLE = "zanzibar";
export const PROJECT = { files: 10_000, changed: 60 };

const WORDS =
  "amber brisk copper dusty eager faded gentle hollow idle jagged keen lunar mellow narrow opaque pale quiet rapid silver tidy upper vivid warm yellow anchor bridge cabinet dial engine ferry gasket harbor inkwell jigsaw kettle ladder meadow nozzle orchard pulley quill rudder sprocket trellis urn valve wagon yardarm rattles leaks drifts stalls hums jams flickers creaks tilts sticks of the and in on a with from".split(
    " ",
  );
let seed = 7;
const next = () => (seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff) >>> 8;
function words(length) {
  let text = "";
  while (text.length < length) text += (text && " ") + WORDS[next() % WORDS.length];
  text = text.slice(0, Math.max(0, length));
  return text.endsWith(" ") ? `${text.slice(0, -1)}s` : text;
}

/** A line of a text: its length or [length, mark, indent, bits of code, bold, links]. */
function line(shape) {
  if (typeof shape === "number") return words(shape);
  const [length, mark, indent, code, bold, links] = shape;
  const start = " ".repeat(indent);
  if (mark.startsWith("```")) return start + mark;
  if (mark.startsWith("|")) {
    const dashes = mark.endsWith("-");
    const cells = Math.max(1, mark.replace("-", "").length - 1);
    const width = Math.max(3, Math.floor((length - cells - 1) / cells) - 2);
    return `${start}|${Array.from({ length: cells }, () => ` ${dashes ? "-".repeat(width) : words(width)} `).join("|")}|`;
  }
  const marks = [
    ...Array.from({ length: code }, () => `\`${words(4 + (next() % 14))}\``),
    ...Array.from({ length: bold }, () => `**${words(6 + (next() % 14))}**`),
    ...Array.from({ length: links }, () => `[${words(10)}](https://example.com/a)`),
  ];
  let text = start + (mark && `${mark} `);
  const left = Math.max(1, length - text.length - marks.reduce((sum, one) => sum + one.length + 2, 0));
  const step = Math.max(1, Math.floor(left / (marks.length + 1)));
  for (const one of marks) text += `${words(step)} ${one} `;
  return text + words(step);
}
const text = (shape) =>
  shape.x
    ? shape.x.map(line).join("\n")
    : Array.from({ length: shape.n }, () => words(Math.round((shape.l / shape.n - 1) * (0.3 + (next() % 140) / 100)))).join("\n");

/** The page an agent drew, as tall at each width as its row says. */
function page(heights) {
  const at = [...heights].sort((a, b) => a[0] - b[0]);
  const tall = at.map(([width, height], i) => {
    const [width2, height2] = at[i + 1] ?? [width + 1, height];
    const slope = (height2 - height) / (width2 - width);
    return `@media (min-width:${i ? width : 0}px){main{height:calc(${(height - slope * width).toFixed(2)}px + ${(slope * 100).toFixed(3)}vw)}}`;
  });
  const row = () => `<tr><td>${words(22)}</td><td class="n">${next() % 1000}</td><td class="n">${next() % 100} %</td></tr>`;
  const bar = (_, i) => `<rect x="${i * 50}" y="${next() % 40}" width="36" height="60" rx="4" fill="var(--c${i % 3})"/>`;
  const part = () =>
    `<section><h2>${words(24)}</h2><p>${words(260)}</p><table>${Array.from({ length: 5 }, row).join("")}</table><svg viewBox="0 0 600 60" width="100%" height="60">${Array.from({ length: 12 }, bar).join("")}</svg></section>`;
  const parts = Math.max(1, Math.ceil(Math.max(...at.map(([, height]) => height)) / 330));
  return `<!doctype html><html><head><meta charset="utf-8"><style>:root{color-scheme:light dark;--c0:#4f7cff;--c1:#e5734a;--c2:#3aa981}*{box-sizing:border-box}body{margin:0;font:14px/1.5 system-ui,sans-serif}main{overflow:hidden}section{border:1px solid #8884;border-radius:12px;padding:16px;margin:0 0 16px;display:grid;gap:8px}h2{font-size:16px;margin:0}p{margin:0}table{border-collapse:collapse;width:100%}td{padding:6px 8px;border-bottom:1px solid #8883}.n{text-align:right}${tall.join("\n")}</style></head><body><main>${Array.from({ length: parts }, part).join("")}</main></body></html>`;
}

const template = gunzipSync(readFileSync(join(here, "turns.ndjson.gz"))).toString().trim().split("\n").map((row) => JSON.parse(row));
const about = template.shift();
const tables = [];
for (const row of template) {
  if (!Array.isArray(row)) tables.push({ ...row, name: row.table.replace("orchestration_v2_projection_", ""), rows: [] });
  else tables.at(-1).rows.push(row);
}
const COUNTED = new Set(["ordinal", "app_run_ordinal", "appRunOrdinal", "ordinal_within_scope", "ordinalWithinScope"]);
const whole = new Set();
for (const { once, rows } of tables) if (once) for (const row of rows) if (row[0]?.i) whole.add(row[0].i);
const snake = (key) => key.replace(/[A-Z]/g, (letter) => `_${letter.toLowerCase()}`);
// What each table's counters start with in the template. Some count the turns of the thread, some those of the agent's session.
const starts = new Map();
for (const { name, columns, once, rows } of tables)
  if (!once) columns.forEach((column, i) => COUNTED.has(column) && starts.set(`${name}/${column}`, Math.min(...rows.map((row) => row[i]).filter((n) => typeof n === "number"))));
const itemsInTurn = new Map();
const runOf = (row, columns) => {
  const id = row[columns.indexOf("run_id")]?.i ?? "";
  return Number(/ordinal(?:%(?:25)*3A|:)(\d+)$/.exec(id)?.[1] ?? 0);
};

export function makeHome(folder) {
  const userdata = join(folder, "userdata");
  const project = join(folder, "project");
  mkdirSync(join(userdata, "attachments"), { recursive: true });
  writeFileSync(join(userdata, "statev2.sqlite"), gunzipSync(readFileSync(join(here, "seed.sqlite.gz"))));
  // Titles are the stand-in's too. No update is looked for while it is measured.
  writeFileSync(
    join(userdata, "settings.json"),
    JSON.stringify({ textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" } }),
  );
  const db = new DatabaseSync(join(userdata, "statev2.sqlite"));
  db.exec("PRAGMA foreign_keys=OFF; PRAGMA synchronous=OFF; BEGIN");
  const [home] = db.prepare("select * from projection_projects").all();
  // The two threads by which a server made the seed are not part of it.
  for (const { name } of db.prepare("select name from sqlite_schema where type='table' and name like 'orchestration_v2%'").all())
    if (db.prepare("select 1 from pragma_table_info(?) where name='thread_id'").get(name)) db.exec(`delete from ${name} where thread_id like 'parity-%'`);
  const now = Date.now();
  const has = new Map();
  const insert = (table, columns) => {
    if (!has.has(table)) {
      const known = new Set(db.prepare("select name from pragma_table_info(?)").all(table).map(({ name }) => name));
      const both = columns.filter((name) => known.has(name));
      has.set(table, both.length ? { both, run: db.prepare(`insert into ${table} (${both.join(",")}) values (${both.map(() => "?").join(",")})`) } : null);
    }
    return has.get(table);
  };

  function thread(id, title, turns, age, last) {
    const used = now - age;
    let tile = 0;
    let pages = 0;
    let at = "";
    const total = Math.ceil(turns / about.runs);
    const time = (rank) => new Date(used - ((total - 1 - tile) * about.times + (about.times - rank)) * 2000).toISOString();
    const shift = (n) => tile * about.runs - about.firstRun + 1 + n;
    const ident = (value) => {
      const shared = whole.has(value);
      const own = shared ? 0 : tile;
      const numbered = shared ? value : value.replace(/((?:ordinal|name)(?:%(?:25)*3A|:))(\d+)/g, (_, before, n) => before + Math.max(0, own * about.runs - about.firstRun + 1 + Number(n)));
      return numbered.replaceAll("heavy-5", id).replace(/~([0-9a-z]+)\.(u|\d+)/g, (_, n, length) => {
        const h = createHash("sha256").update(`${id}/${own}/${n}`).digest("hex");
        return length === "u" ? `${h.slice(0, 8)}-${h.slice(8, 12)}-4${h.slice(13, 16)}-8${h.slice(17, 20)}-${h.slice(20, 32)}` : h.slice(0, Number(length));
      });
    };
    const value = (v, key) => {
      if (typeof v === "number" && COUNTED.has(key)) {
        if (v >= 1_000_000) return v + shift(0) * 1_000_000;
        return v - (starts.get(`${at}/${snake(key)}`) ?? v) + 1 + tile * about.runs;
      }
      if (v === null || typeof v !== "object") return v;
      if (Array.isArray(v)) return key === "attachments" ? [] : v.map((one) => value(one, key));
      if (key === "attachmentsByQuestionId") return {};
      if ("t" in v) return time(v.t);
      if ("i" in v) return /^native(Thread|Turn|Item|Request)Ids$/.test(key) ? "strong" : ident(v.i);
      if ("j" in v) return value(v.j, key);
      if ("o" in v) {
        const left = v.o.filter(([name, one]) => !["mediaSizes", "toolIcon", "projectIcon"].includes(name) && !(name === "icon" && one && typeof one === "object"));
        const made = Object.fromEntries(left.map(([name, one]) => [name, value(one, name)]));
        if (made.htmlRender?.heights) {
          const h = createHash("sha256").update(`${id}/page/${pages++}`).digest("hex");
          made.htmlRender.attachmentId = `${id}-${h.slice(0, 8)}-${h.slice(8, 12)}-4${h.slice(13, 16)}-8${h.slice(17, 20)}-${h.slice(20, 32)}-html`;
          writeFileSync(join(userdata, "attachments", `${made.htmlRender.attachmentId}.html`), page(made.htmlRender.heights));
        }
        return made;
      }
      if (/url$/i.test(key)) return "https://example.com/a";
      const made = text(v);
      return key === "kind" && made.length === 8 ? "t3_tools" : made;
    };
    let count = 0;
    let end;
    for (; tile < total; tile++) {
      for (const { table, name, columns, once, rows } of tables) {
        if (once && tile > 0) continue;
        at = name;
        const into = insert(table, columns);
        if (!into) continue;
        for (const shaped of rows) {
          // The last round may be cut short: only its first turns.
          const run = name === "runs" ? shaped[columns.indexOf("ordinal")] : runOf(shaped, columns) || turnOf(name, shaped, columns);
          if (!once && run && shift(run) > turns) continue;
          const row = Object.fromEntries(columns.map((column, i) => [column, value(shaped[i], column)]));
          if (name === "threads") {
            Object.assign(row.payload_json, {
              title, projectId: home.project_id, branch: null, worktreePath: null, linkedPullRequest: null, forkedFrom: null,
              archivedAt: null, deletedAt: null, settledOverride: null, settledAt: null, snoozedUntil: null, snoozedAt: null,
              updatedAt: new Date(used).toISOString(), providerInstanceId: "claudeAgent",
              modelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-4-6" },
            });
            for (const key of ["autoSettleDisabledAt", "rollbackRequestId", "rollbackFailure", "pullRequests", "pinnedAt", "group", "activeOrderAt", "unsettledAt"]) delete row.payload_json[key];
            Object.assign(row, {
              title, project_id: home.project_id, archived_at: null, deleted_at: null, updated_at: new Date(used).toISOString(),
              provider_instance_id: "claudeAgent", default_provider: "claudeAgent", fork_run_ids_json: null,
            });
          }
          if (name === "provider_threads") {
            if ("last_run_ordinal" in row) row.last_run_ordinal = turns;
            if (row.payload_json.lastRunOrdinal) row.payload_json.lastRunOrdinal = turns;
          }
          if (name === "turn_items") {
            count += 1;
            if (row.type === "assistant_message" && (!end || row.payload_json.ordinal > end.ordinal)) end = { ordinal: row.payload_json.ordinal, item: row.turn_item_id, message: row.payload_json.messageId };
          }
          into.run.run(
            ...into.both.map((column) => {
              const one = row[column];
              return one !== null && typeof one === "object" ? JSON.stringify(one) : typeof one === "boolean" ? Number(one) : one;
            }),
          );
        }
      }
    }
    if (last && end) {
      // The words by which the measuring knows that this very thread is on the screen.
      db.prepare("update orchestration_v2_projection_turn_items set payload_json=json_set(payload_json,'$.text',?) where turn_item_id=?").run(last, end.item);
      if (end.message) db.prepare("update orchestration_v2_projection_messages set payload_json=json_set(payload_json,'$.text',?), search_text=? where message_id=?").run(last, last.toLowerCase(), end.message);
    }
    return count;
  }

  const each = about.items / about.runs;
  const made = {};
  THREADS.forEach(({ title, items, last }, i) => {
    made[title] = thread(`bench-${i + 1}`, title, Math.max(3, Math.round(items / each)), (i + 1) * 3_600_000, last);
  });
  // Between the measured ones and those that only stand in the list, whose words stay what they were without these three.
  const before = seed;
  thread("bench-pictures", PICTURES.title, PICTURES.turns, 5.3 * 3_600_000, PICTURES.last);
  thread("bench-videos", VIDEO.title, VIDEO.turns, 5.6 * 3_600_000, VIDEO.last);
  // Between the first and the second of those that only stand in the list, by when it was used and by its last message, which the
  // apps sort by: in a short thread that is up to 46 minutes earlier, in this one two.
  made[NINTH.title] = thread("bench-ninth", NINTH.title, Math.max(3, Math.round(NINTH.items / each)), 6.85 * 3_600_000, NINTH.last);
  made.media = addMedia(db, { userdata, project, pictures: "bench-pictures", videos: "bench-videos" });
  seed = before;
  for (let i = 0; i < MORE; i++) thread(`bench-more-${i + 1}`, i === MORE - 1 ? `${FAR.typed} ${FAR.found}` : words(18 + (next() % 30)), 3, (i + 6) * 3_600_000);
  // The keys open threads by their place, so a thread in another place would spoil other steps too. That of the warming up comes above all.
  const spoken = "(select max(created_at) from orchestration_v2_projection_messages m where m.thread_id = t.thread_id and m.role = 'user')";
  for (const by of ["t.updated_at", spoken]) {
    const place = db.prepare(`select t.thread_id id from orchestration_v2_projection_threads t order by ${by} desc`).all().findIndex(({ id }) => id === "bench-ninth") + 2;
    if (place !== 9) throw new Error(`the ninth thread is in place ${place}`);
  }
  // The first checkpoint of a thread follows none.
  db.exec(`update orchestration_v2_projection_checkpoints set parent_checkpoint_id=null, payload_json=json_set(payload_json,'$.parentCheckpointId',null)
    where thread_id like 'bench-%' and parent_checkpoint_id not in (select checkpoint_id from orchestration_v2_projection_checkpoints)`);
  const old = home.workspace_root;
  db.prepare("update projection_projects set workspace_root=?").run(resolve(project));
  db.prepare("update orchestration_events set payload_json=replace(payload_json,?,?)").run(old, resolve(project));
  db.exec("COMMIT; PRAGMA wal_checkpoint(TRUNCATE)");
  db.close();

  // The project: many small files, and some that were changed since the last commit.
  const git = (...args) => execFileSync("git", ["-C", project, "-c", "user.name=bench", "-c", "user.email=bench@example.com", "-c", "commit.gpgsign=false", ...args], { stdio: "ignore" });
  mkdirSync(project, { recursive: true });
  const source = (n) => Array.from({ length: n }, () => `const ${words(6).replaceAll(" ", "_")} = "${words(40)}";`).join("\n") + "\n";
  const files = [];
  for (let i = 0; i < PROJECT.files; i++) {
    const dir = join(project, `part-${Math.floor(i / 500)}`, `group-${Math.floor(i / 25) % 20}`);
    if (i % 25 === 0) mkdirSync(dir, { recursive: true });
    const file = join(dir, `${WORDS[i % 48]}-${i}.ts`);
    files.push(file);
    writeFileSync(file, source(12));
  }
  writeFileSync(join(project, `${NEEDLE}.ts`), source(12));
  git("init", "-q", "-b", "main");
  git("add", "-A");
  git("commit", "-qm", "the project");
  for (let i = 0; i < PROJECT.changed; i++) writeFileSync(files[i * 150], source(30));
  return made;
}

/** Rows without a run of their own belong to the run of what they point at. */
function turnOf(name, row, columns) {
  if (itemsInTurn.size === 0) {
    for (const { name: table, columns: names, rows } of tables) {
      if (table === "turn_items") for (const one of rows) itemsInTurn.set(one[names.indexOf("turn_item_id")].i, runOf(one, names));
      if (table === "nodes") for (const one of rows) itemsInTurn.set(one[names.indexOf("node_id")].i, runOf(one, names));
      if (table === "run_attempts") for (const one of rows) itemsInTurn.set(one[names.indexOf("attempt_id")].i, runOf(one, names));
    }
  }
  const by = { orchestration_v2_turn_item_positions: "turn_item_id", runtime_requests: "node_id", provider_turns: "run_attempt_id" }[name];
  return by ? itemsInTurn.get(row[columns.indexOf(by)]?.i) ?? 0 : 0;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) console.log(JSON.stringify(makeHome(resolve(process.argv[2]))));
