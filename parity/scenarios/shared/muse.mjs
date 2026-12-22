// What the scenarios of Muse share.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";

export const MUSE = {
  agent: "muse",
  model: { instanceId: "muse", model: "muse-parity-1" },
  settings: { providerInstances: { muse: { driver: "muse", enabled: true, config: {} } } },
  racing: { "provider-session.updated": "written by the session as it opens while the run's start stores its own events" },
};

/** The folder of the attachments and their random ids differ. */
const placed = (value) =>
  JSON.parse(
    JSON.stringify(value)
      .replace(/[^"\s\\]*\/attachments\//g, "ATTACHMENTS/")
      .replace(/(ATTACHMENTS\/[^"\s\\]*?)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "$1ID"),
  );

function logged(t) {
  const path = join(dirname(t.project), "muse.log");
  if (!existsSync(path)) return [];
  return readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

/** What a Muse started as `chosen` says was asked. */
function requests(t, chosen) {
  const entries = logged(t);
  const pids = new Set(entries.filter((entry) => entry.start && chosen(entry.start)).map((entry) => entry.pid));
  return entries.filter((entry) => pids.has(entry.pid)).map(({ pid: _pid, ...entry }) => entry);
}

/** What the Muses that hold a session were asked: the status checks run beside them. */
export function asked(t) {
  // Where the server's tools are and the token for them differ by server.
  return placed(
    requests(t, (args) => !args.includes("--disable-write")).map((entry) => {
      if (!entry.params?.config) return entry;
      const { config, ...params } = entry.params;
      const names = Object.keys(config.mcpServers);
      return { ...entry, params: { ...params, config: { mcpServers: names } } };
    }),
  );
}

/** What the Muses that write texts were asked, each in an empty folder of its own. */
export const written = (t) =>
  JSON.parse(
    JSON.stringify(requests(t, (args) => args.includes("--disable-write") && !args.includes("--no-session-log"))).replace(
      /[^"\s\\]*\/t3code-muse-text-[A-Za-z0-9._-]+/g,
      "TEXT_FOLDER",
    ),
  );
