// What the scripted OpenCode 2 was asked. A request that only reads is counted
// once; of what carries the token or the address of a run, or names tools a
// server does not have yet, the kind of value counts. Only a read of talia's own
// is left out.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";

/**
 * Reads only talia makes: what a session that is gone left in the inbox. Upstream reconnects inside
 * its session and knows, but forgets it with its process.
 */
const TALIAS = /^\/api\/session\/[^/]+\/inbox$/;

/** The keys whose values differ between servers. */
const OWN = new Set(["url", "Authorization", "value", "config"]);

/** The user's servers are added and removed together, and the goals of all sessions read: they arrive in any order. */
const TOGETHER = /^\/api\/(experimental\/mcp\/t3u-|rpc\/opencode\.goal\/get$)/;
const which = ({ path, body }) => `${path} ${body?.input?.sessionID ?? ""}`;
function sortTogether(entries) {
  for (let start = 0; start < entries.length; start += 1) {
    let end = start;
    while (TOGETHER.test(entries[end]?.path ?? "") && entries[end].method === entries[start].method) end += 1;
    if (end - start > 1) {
      const together = entries.slice(start, end).sort((a, b) => which(a).localeCompare(which(b)));
      entries.splice(start, end - start, ...together);
      start = end - 1;
    }
  }
  return entries;
}

/** `value` with its keys in order: a server writes a query's in its own. */
function ordered(value) {
  if (typeof value !== "object" || value === null) return value;
  if (Array.isArray(value)) return value.map(ordered);
  return Object.fromEntries(Object.keys(value).sort().map((key) => [key, ordered(value[key])]));
}

/** `value` with what is a server's own replaced by its type. */
function redacted(value, key) {
  if (typeof value === "object" && value !== null) {
    if (Array.isArray(value)) return value.map((inner) => redacted(inner));
    return Object.fromEntries(Object.entries(value).map(([name, inner]) => [name, redacted(inner, name)]));
  }
  // `config` as an object is walked into; as the server's own text it is not.
  return OWN.has(key) ? typeof value : value;
}

export function recordOpencode2(t) {
  const path = join(dirname(t.project), "opencode2.log");
  const entries = existsSync(path)
    ? readFileSync(path, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line))
    : [];
  const reads = new Set();
  const asked = [];
  for (const { pid: _pid, ...entry } of entries) {
    if (entry.method === "GET" && TALIAS.test(entry.path)) continue;
    // How often a server is started or read depends on when a probe runs.
    if (entry.start || entry.method === "GET") reads.add(JSON.stringify(ordered(redacted(entry))));
    // The instructions and T3's own server carry what is one server's own.
    else asked.push(/\/(mcp|instructions)\//.test(entry.path ?? "") ? redacted(entry) : entry);
  }
  t.record("what opencode was asked", sortTogether(asked));
  t.record("what opencode was read", [...reads].sort().map((line) => JSON.parse(line)));
}
