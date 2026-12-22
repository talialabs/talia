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

/** What the Muses that hold a session were asked: the status checks run beside them. */
export function asked(t) {
  const path = join(dirname(t.project), "muse.log");
  if (!existsSync(path)) return [];
  const entries = readFileSync(path, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const held = new Set(entries.filter((entry) => entry.start && !entry.readOnly).map((entry) => entry.pid));
  // Where the server's tools are and the token for them differ by server.
  return placed(
    entries
      .filter((entry) => held.has(entry.pid))
      .map(({ pid: _pid, ...entry }) => {
        if (!entry.params?.config) return entry;
        const { config, ...params } = entry.params;
        const names = Object.keys(config.mcpServers);
        return { ...entry, params: { ...params, config: { mcpServers: names } } };
      }),
  );
}
