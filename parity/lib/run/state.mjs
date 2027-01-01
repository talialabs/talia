// What a server left behind: database rows, its settings files, the project's
// git state and what it said to the `claude` it started. Read after the server
// has stopped, as records to compare.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";

// The journals a workflow body is replayed from are each server's own: upstream
// keeps Effect's cluster tables, talia one of its own.
const PRIVATE_TABLES = /^(cluster_|talia_)/;

// Compared per type and by command, not as tables.
const EVENT_TABLES = ["orchestration_events", "orchestration_v2_events"];

// Written when a server first tidies its log, a minute after it started: whether
// a scenario lasts that long, and what was stored by then, is the machine's to say.
const TIDIED = new Set(["event-log-prune-mark", "legacy-receipts-through"]);
// One for each run of the server, which the pin does not write yet (upstream's 7d8f43233).
const RUN = "event-log-run:";

const parse = (text) => {
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
};

function cell(value) {
  if (value instanceof Uint8Array) {
    return `<blob of ${value.length} bytes ${createHash("sha256").update(value).digest("hex").slice(0, 12)}>`;
  }
  if (typeof value === "bigint") return Number(value);
  if (typeof value === "string" && /^[[{]/.test(value)) return parse(value);
  return value;
}

const readRows = (db, table, order) =>
  db
    .prepare(`select * from "${table}" ${order}`)
    .all()
    .map((row) => Object.fromEntries(Object.entries(row).map(([key, value]) => [key, cell(value)])));

function databaseRecords(file, commands) {
  if (!existsSync(file)) return [{ label: "database", kind: "db", value: "there is no statev2.sqlite" }];
  // Read-write, so that a server which was killed gets its log recovered.
  const db = new DatabaseSync(file, { timeout: 5000 });
  try {
    const tables = db.prepare("select name, sql from sqlite_master where type = 'table' order by name").all();
    const virtual = tables.filter((table) => /^create virtual table/i.test(table.sql ?? "")).map((t) => t.name);
    // The shadow tables of a full-text index are its private encoding.
    const shadow = (name) => virtual.some((prefix) => name.startsWith(`${prefix}_`));
    const records = [];
    const events = [];
    for (const { name } of tables) {
      if (shadow(name) || name === "sqlite_sequence" || PRIVATE_TABLES.test(name)) continue;
      try {
        if (EVENT_TABLES.includes(name)) {
          events.push(...readRows(db, name, "order by sequence").map((row) => ({ table: name, ...row })));
        } else {
          const rows = readRows(db, name, "").filter((row) => !TIDIED.has(row.projection_name) && !row.projection_name?.startsWith?.(RUN));
          records.push({ label: `db ${name}`, kind: "db", scope: `db:${name}`, value: rows, unordered: true });
        }
      } catch (error) {
        // A target's table of another shape is a difference, not the end of the run.
        records.push({ label: `db ${name}`, kind: "db", scope: `db:${name}`, value: `unreadable: ${error.message}` });
      }
    }
    events.sort((a, b) => a.sequence - b.sequence);
    records.push({
      label: "event order",
      kind: "db",
      scope: "db:event-order",
      value: events.map((event) => `${event.sequence} ${event.event_type}`),
    });
    const without = ({ sequence, ...rest }) => rest;
    for (const type of [...new Set(events.map((event) => event.event_type))].sort()) {
      records.push({
        label: `event ${type}`,
        kind: "event",
        scope: `event:${type}`,
        value: events.filter((event) => event.event_type === type).map(without),
        rows: [`event:${type}`],
      });
    }
    // What each command the scenario sent did.
    for (const [index, { commandId, type, label }] of commands.entries()) {
      records.push({
        label: `events of ${label}`,
        kind: "event",
        scope: `command:${type}`,
        value: events.filter((event) => event.command_id === commandId).map(without),
        rows: [`command:${type}`],
        order: index,
      });
    }
    return records;
  } finally {
    db.close();
  }
}

function fileRecords(sandbox) {
  return ["settings.json", "keybindings.json"].map((name) => {
    const file = join(sandbox.base, "userdata", name);
    return {
      label: name,
      kind: "file",
      scope: `file:${name}`,
      value: existsSync(file) ? parse(readFileSync(file, "utf8")) : "<no file>",
    };
  });
}

function projectRecord(sandbox) {
  const git = (...args) =>
    execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" })
      .split("\n")
      .filter(Boolean);
  const changed = git("status", "--porcelain=v1", "-uall");
  return {
    label: "project",
    kind: "file",
    scope: "file:project",
    value: {
      changed: changed.map((line) => {
        const path = join(sandbox.project, line.slice(3));
        return { line, content: existsSync(path) ? readFileSync(path, "utf8") : null };
      }),
      refs: git("for-each-ref", "--format=%(refname) %(tree)"),
      log: git("log", "--format=%s"),
    },
  };
}

export function claudeLog(sandbox) {
  if (!existsSync(sandbox.claudeLog)) return [];
  return readFileSync(sandbox.claudeLog, "utf8").split("\n").filter(Boolean).map(parse);
}

/**
 * The conversations the server held with `claude`. Version and sign-in probes
 * run on timers, so they are left out.
 */
function claudeRecords(sandbox) {
  const processes = new Map();
  for (const { pid, ...entry } of claudeLog(sandbox)) {
    if (!processes.has(pid)) processes.set(pid, []);
    processes.get(pid).push(entry);
  }
  const conversations = [];
  const oneShots = [];
  const agents = [];
  for (const entries of processes.values()) {
    const args = entries.find((entry) => entry.args)?.args ?? [];
    if (entries[0].agy) {
      if (entries.some((entry) => entry.prompt !== undefined)) agents.push(entries);
    } else if (args.includes("--json-schema")) oneShots.push({ args });
    else if (entries.some((entry) => entry.prompt !== undefined)) conversations.push(entries);
  }
  return [
    { label: "claude conversations", kind: "claude", scope: "claude", value: conversations },
    { label: "claude one-shot calls", kind: "claude", scope: "claude", value: oneShots, unordered: true },
    ...(agents.length > 0 ? [{ label: "agy conversations", kind: "claude", scope: "claude", value: agents }] : []),
  ];
}

export function codexLog(sandbox) {
  if (!existsSync(sandbox.codexLog)) return [];
  return readFileSync(sandbox.codexLog, "utf8").split("\n").filter(Boolean).map(parse);
}

/** What each `codex app-server` with a thread was asked; probes are left out. */
function codexRecords(sandbox) {
  if (!existsSync(sandbox.codexLog)) return [];
  const processes = new Map();
  for (const line of readFileSync(sandbox.codexLog, "utf8").split("\n").filter(Boolean)) {
    // The credential of each session is its own secret.
    const { pid, ...entry } = parse(line.replaceAll(/"Bearer [^"]+"/gu, '"Bearer <credential>"'));
    if (!processes.has(pid)) processes.set(pid, []);
    processes.get(pid).push(entry);
  }
  const conversations = [...processes.values()]
    .filter((entries) => entries.some((entry) => entry.method?.startsWith("thread/")));
  return [{ label: "codex conversations", kind: "claude", scope: "codex", value: conversations }];
}

export function stateRecords(sandbox, commands) {
  return [
    ...databaseRecords(join(sandbox.base, "userdata", "statev2.sqlite"), commands),
    ...fileRecords(sandbox),
    projectRecord(sandbox),
    ...claudeRecords(sandbox),
    ...codexRecords(sandbox),
  ];
}
