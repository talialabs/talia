// Imports homes of upstream's own server with `talia import` and compares what
// talia then answers with what upstream answers on the same home.
//
//   scripts/heavy crates/talia-import/upstream/prove target/debug/talia
//   scripts/heavy crates/talia-import/upstream/prove target/debug/talia --record
//
// --record also writes the busy home's rows to tests/fixtures/busy.json, which
// the crate's own tests import.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { cpSync, existsSync, lstatSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";

import { UPSTREAM } from "../../../parity/lib/upstream.mjs";
import { busy, calm, goOn, read, SECRET } from "./home.mjs";

const run = (name) => import(`../../../parity/lib/run/${name}.mjs`);
const { readIgnored } = await run("compare");
const { createRoot, createSandbox, removeRoot } = await run("sandbox");
const { killEverything } = await run("server");
const { runSide } = await run("side");
const { judge } = await run("verdict");

const [binary, ...flags] = process.argv.slice(2);
const talia = resolve(binary);
const serve = "serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";
const UPSTREAM_SERVER = `node {upstream}/apps/server/src/bin.ts ${serve}`;
const TALIA_SERVER = `'${talia}' ${serve}`;

const root = createRoot();
process.on("exit", () => {
  killEverything();
  if (flags.includes("--keep")) console.log(`kept ${root}`);
  else removeRoot(root);
});
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => process.exit(1));

let failed = 0;
const check = (what, holds, detail = "") => {
  console.log(`${holds ? "ok  " : "FAIL"}  ${what}${holds || !detail ? "" : `\n      ${detail}`}`);
  if (!holds) failed += 1;
};

/** Every path below `folder` with a hash of what is there. */
const fingerprint = (folder) => {
  const found = {};
  const visit = (path) => {
    const stat = lstatSync(path);
    if (stat.isDirectory()) {
      found[path] = "folder";
      for (const name of readdirSync(path).sort()) visit(join(path, name));
    } else if (stat.isFile()) {
      found[path] = `${stat.mtimeMs} ${createHash("sha256").update(readFileSync(path)).digest("hex")}`;
    } else found[path] = "other";
  };
  visit(folder);
  return found;
};
const changed = (before, after) =>
  [...new Set([...Object.keys(before), ...Object.keys(after)])].filter((path) => before[path] !== after[path]);

const importHome = (from, to) =>
  execFileSync(talia, ["import", "--from", from, "--to", to], { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] });

/** Another place for a server to run, with the project and login of `origin`. */
const beside = (origin, name, base) => {
  const sandbox = createSandbox(root, name);
  rmSync(sandbox.base, { recursive: true });
  base(sandbox.base);
  sandbox.env.HOME = origin.home;
  return sandbox;
};
const play = async (scenario, sandbox, command) => {
  const side = await runSide({ scenario, sandbox, command, upstream: UPSTREAM });
  if (side.error) {
    if (existsSync(sandbox.serverLog)) console.error(readFileSync(sandbox.serverLog, "utf8").slice(-3000));
    throw new Error(`${scenario.title} in ${sandbox.dir}: ${side.error.message}`);
  }
  return side;
};
const contains = (folder, text) => {
  try {
    execFileSync("grep", ["-rqF", text, folder]);
    return true;
  } catch {
    return false;
  }
};

const rowsOf = (file) => {
  const db = new DatabaseSync(file, { readOnly: true });
  const name = (text) => `"${text}"`;
  const tables = db
    .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' AND sql NOT LIKE 'CREATE VIRTUAL%'")
    .all()
    .map((row) => row.name)
    .filter((table) => !/^sqlite_|_search_|^auth_|^effect_sql_migrations$/.test(table))
    .sort();
  const rows = {};
  for (const table of tables) {
    const columns = db.prepare("SELECT name FROM pragma_table_info(?)").all(table).map((row) => row.name);
    const found = db.prepare(`SELECT ${columns.map(name).join(", ")} FROM ${name(table)}`).all();
    if (found.length > 0) rows[table] = { columns, rows: found.map((row) => columns.map((column) => row[column])) };
  }
  db.close();
  return rows;
};

try {
  const origin = createSandbox(root, "origin");
  await play(calm(origin), origin, UPSTREAM_SERVER);

  // A calm home, its app stopped.
  const before = fingerprint(origin.base);
  const target = beside(origin, "talia1", (base) => console.log(importHome(origin.base, base)));
  const touched = changed(before, fingerprint(origin.base));
  check("the source is byte for byte what it was", touched.length === 0, touched.join(", "));
  check("no secret came along", !contains(target.base, SECRET));

  const names = ["talk", "tree"];
  const same = beside(origin, "theirs", (base) => cpSync(origin.base, base, { recursive: true }));
  const theirs = await play(read(names), same, UPSTREAM_SERVER);
  const ours = await play(read(names), target, TALIA_SERVER);
  for (const side of [theirs, ours]) {
    // Which repositories the projects are is found out meanwhile, so it comes
    // before or after this.
    const { items } = side.records.find((record) => record.label === "shell").value;
    items.sort((a, b) => (a.kind === "synchronized") - (b.kind === "synchronized"));
  }
  if (flags.includes("--keep")) {
    for (const [name, side] of Object.entries({ theirs, ours })) {
      writeFileSync(join(root, `${name}.json`), JSON.stringify(side.records, null, 1));
    }
  }
  const wanted = (step) => /^(shell|thread|projection)/.test(step.label);
  for (const step of judge(theirs, ours, readIgnored()).filter(wanted)) {
    check(`${step.label}: the same answer as upstream's`, step.status === "pass", step.detail);
  }

  // The same home with work going on, its app running.
  let copied;
  const live = join(root, "live");
  const working = busy(async () => {
    const listed = Object.keys(fingerprint(origin.base));
    copied = importHome(origin.base, live);
    console.log(copied);
    const added = Object.keys(fingerprint(origin.base)).filter((path) => !listed.includes(path));
    check("nothing appeared in the home of the running app", added.length === 0, added.join(", "));
    if (flags.includes("--record")) {
      const file = join(root, "busy.sqlite");
      const db = new DatabaseSync(join(origin.base, "userdata", "statev2.sqlite"), { readOnly: true });
      db.exec(`VACUUM INTO '${file}'`);
      db.close();
      const text = JSON.stringify(rowsOf(file)).replaceAll(root, "/home/parity").replaceAll(root.replaceAll(/[^a-zA-Z0-9]/g, "-"), "-home-parity");
      const lines = text.replaceAll("],[", "],\n[").replaceAll(/\},"(?=\w+":\{"columns)/g, '},\n"');
      writeFileSync(join(import.meta.dirname, "../tests/fixtures/busy.json"), `${lines}\n`);
    }
  });
  await play(working, origin, UPSTREAM_SERVER);

  const transcripts = join(origin.home, ".claude");
  const written = fingerprint(transcripts);
  const next = beside(origin, "talia2", (base) => renameSync(live, base));
  const seen = {};
  await play(goOn(["talk", "tree", "asking"], seen), next, TALIA_SERVER);
  check(
    "the imported home starts nothing by itself",
    // Asking an agent for its models and login is no work.
    !seen.before.some((entry) => entry.prompt !== undefined || entry.args?.some((arg) => /^--(resume|session-id)/.test(arg))),
    JSON.stringify(seen.before),
  );
  for (const name of ["talk", "tree", "asking"]) {
    check(`a new message in ${name} is answered`, seen[name].status === "completed", JSON.stringify(seen[name]));
  }
  const prompts = JSON.stringify(seen.after);
  check("the queued message stayed behind", !prompts.includes("hello from the queue"));
  const resumed = seen.after.filter((entry) => entry.args?.some((arg) => arg.startsWith("--resume")));
  check("each went on in its own session", resumed.length === 3, JSON.stringify(resumed));
  check(
    "each of those is a fork",
    resumed.every((entry) => entry.args.includes("--fork-session")),
    JSON.stringify(resumed),
  );
  const rewritten = changed(written, fingerprint(transcripts)).filter((path) => written[path] !== undefined && written[path] !== "folder");
  check("no transcript of the app was written to", rewritten.length === 0, rewritten.join(", "));
} catch (error) {
  console.error(error);
  failed += 1;
}
console.log(failed === 0 ? "\nall as it should be" : `\n${failed} failed`);
process.exit(failed === 0 ? 0 : 1);
