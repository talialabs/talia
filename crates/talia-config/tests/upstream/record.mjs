// Records what upstream's server answers about itself: the first item of the
// config stream, server.getConfig, the lifecycle events and server.probe.
// Started by record.sh.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { withUpstream } from "../../../talia-web/tests/upstream/upstream.mjs";

const expected = join(dirname(fileURLToPath(import.meta.url)), "expected");
mkdirSync(expected, { recursive: true });

await withUpstream(async ({ connect, scrub }) => {
  const client = await connect();
  const write = (name, value) =>
    writeFileSync(join(expected, `${name}.json`), `${JSON.stringify(scrub(value), null, 1)}\n`);
  // Targets come from the machine's network; none of them may be recorded.
  const withoutTargets = (config) => ({ ...config, remoteOpenTargets: [] });

  const lifecycle = await client.stream("subscribeServerLifecycle");
  write("lifecycle", lifecycle.items);

  const stream = await client.stream("subscribeServerConfig", {});
  const [first] = stream.items;
  write("snapshot", { ...first, config: withoutTargets(first.config) });
  write("snapshot-event-types", stream.items.map((item) => item.type));

  const config = await client.call("server.getConfig");
  write("get-config", { ...config, value: withoutTargets(config.value) });
  write("probe", await client.call("server.probe"));
});
