// Records upstream's answer to `tools.agentMcpServers` for the config files of
// `inputs.json`, which `tests/it` lays out again. Started by record.sh.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { withUpstream } from "../../../talia-web/tests/upstream/upstream.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const inputs = JSON.parse(readFileSync(join(here, "inputs.json"), "utf8"));

await withUpstream(
  async ({ connect, scrub, sandbox }) => {
    const { home } = sandbox.dirs;
    for (const [name, text] of Object.entries(inputs.files)) {
      mkdirSync(dirname(join(home, name)), { recursive: true });
      writeFileSync(join(home, name), text.replaceAll("<HOME>", home));
    }
    const client = await connect();
    const exit = await client.call("tools.agentMcpServers", {});
    mkdirSync(join(here, "expected"), { recursive: true });
    // As text, so that the order of the keys is kept and compared.
    const answer = JSON.stringify(scrub(exit.value), null, 1);
    writeFileSync(join(here, "expected", "agent-mcp-servers.json"), `${answer}\n`);
  },
  { settings: inputs.settings },
);

// The diagnostics page. The checkout has no built resource monitor, so upstream
// gives up on it after a few restarts: those are the answers recorded here.
await withUpstream(async ({ connect, scrub }) => {
  const client = await connect();
  const answers = {};
  const telemetry = await client.stream("subscribeResourceTelemetry", {}, { quiet: 10000 });
  answers.subscribeResourceTelemetry = telemetry.items.at(-1);
  const calls = {
    "server.getResourceTelemetryHistory": { windowMs: 900000, bucketMs: 30000 },
    "server.getProcessResourceHistory": { windowMs: 900000, bucketMs: 30000 },
    "server.getProcessDiagnostics": {},
    "server.getTraceDiagnostics": {},
    "server.getHostResources": {},
    "server.signalProcess": { pid: 1, startTimeMs: 0, signal: "SIGINT" },
    "server.retryResourceTelemetry": {},
  };
  for (const [tag, payload] of Object.entries(calls)) {
    answers[tag] = (await client.call(tag, payload)).value;
  }
  const storage = await client.stream("server.getDatabaseStorage", {});
  answers["server.getDatabaseStorage"] = storage.items.at(-1);
  // What the run and the recording machine put in them says nothing.
  const blank = (value, items) => {
    if (Array.isArray(value)) return value.slice(0, items).map((one) => blank(one, items));
    if (typeof value === "number") return 0;
    if (value && typeof value === "object") {
      const entries = Object.entries(value).map(([key, one]) => [key, blank(one, items)]);
      return Object.fromEntries(entries);
    }
    return value;
  };
  answers["server.getTraceDiagnostics"] = blank(answers["server.getTraceDiagnostics"], 0);
  answers["server.getHostResources"] = blank(answers["server.getHostResources"], 1);
  answers["server.getDatabaseStorage"].databaseBytes = 0;
  answers["server.getProcessDiagnostics"].serverPid = 1;
  answers.subscribeResourceTelemetry.attribution.entries = [];
  answers["server.retryResourceTelemetry"].snapshot.attribution.entries = [];
  writeFileSync(
    join(here, "expected", "diagnostics.json"),
    `${JSON.stringify(scrub(answers), null, 1)}\n`,
  );
});
