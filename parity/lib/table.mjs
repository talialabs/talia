// `list.tsv`: reading, writing, and the priority rules.
import * as fs from "node:fs";
import * as path from "node:path";

export const PARITY = path.resolve(import.meta.dirname, "..");
export const LIST = path.join(PARITY, "list.tsv");
const COLUMNS = ["kind", "name", "priority", "status", "defined", "handled", "used_by"];
export const KINDS = ["rpc", "command", "event", "http", "mcp", "setting"];

export const rowId = (row) => `${row.kind}:${row.name}`;

export function readList(file = LIST) {
  const comments = [];
  const rows = [];
  for (const line of fs.readFileSync(file, "utf8").split("\n")) {
    if (line === "") continue;
    if (line.startsWith("#")) {
      comments.push(line);
      continue;
    }
    const cells = line.split("\t");
    if (cells[0] === "kind") continue;
    rows.push(Object.fromEntries(COLUMNS.map((column, i) => [column, cells[i] ?? ""])));
  }
  return { comments, rows };
}

export function writeList({ comments, rows }, file = LIST) {
  const lines = [...comments, COLUMNS.join("\t")];
  for (const row of rows) lines.push(COLUMNS.map((column) => String(row[column]).replace(/[\t\n]/g, " ")).join("\t"));
  fs.writeFileSync(file, `${lines.join("\n")}\n`);
}

/** `priority.tsv`: the first rule whose kind and pattern match decides. */
export function priorityRules() {
  const rules = [];
  for (const line of fs.readFileSync(path.join(PARITY, "priority.tsv"), "utf8").split("\n")) {
    if (line === "" || line.startsWith("#")) continue;
    const [kind, pattern, priority] = line.split("\t");
    // `%` is the wildcard: `*` is part of some names.
    const source = pattern.replace(/[*.+?^${}()|[\]\\]/g, "\\$&").replaceAll("%", ".*");
    rules.push({ kind, pattern, priority: Number(priority), matches: new RegExp(`^${source}$`), used: false });
  }
  return rules;
}

export function priorityOf(rules, kind, name) {
  const rule = rules.find((r) => r.kind === kind && r.matches.test(name));
  if (rule) rule.used = true;
  return rule?.priority ?? 3;
}
