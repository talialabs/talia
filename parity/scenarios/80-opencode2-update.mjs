// An update of an OpenCode 2 whose server URL is the background service the
// user registered: the service is replaced, so that the new release runs, with
// its terminals handed on and what its `service.json` adds to its environment.
// Without that the old release would go on answering.
import { spawn } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { recordOpencode2 } from "./shared/opencode2.mjs";

const FAKE = join(dirname(fileURLToPath(import.meta.url)), "..", "fake-opencode2", "opencode2.mjs");

const freePort = () =>
  new Promise((resolve) => {
    const server = createServer();
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });

/** The entry without what changes from run to run. */
function entry(value) {
  const found = value?.providers?.find((provider) => provider.instanceId === "opencode");
  if (!found) return null;
  const { status, version, installedVersion, message, updateState } = found;
  const { status: state, message: told } = updateState ?? {};
  return { status, version, installedVersion, message, update: updateState ? { status: state, message: told } : null };
}

export default {
  title: "an update replaces the registered opencode 2 service",
  priority: 3,
  agent: "opencode2",
  settings: { providerInstances: { opencode: { driver: "opencode", enabled: false, config: {} } } },
  async run(t) {
    const sandbox = dirname(t.project);
    const port = await freePort();
    writeFileSync(join(sandbox, "opencode2-service-port"), String(port));
    // Where OpenCode's installer puts it, which `opencode upgrade` updates.
    const program = join(t.home, ".opencode", "bin", "opencode");
    mkdirSync(dirname(program), { recursive: true });
    writeFileSync(program, `#!/bin/sh\nexec '${process.execPath}' '${FAKE}' "$@"\n`);
    chmodSync(program, 0o755);
    const configured = join(t.home, ".config", "opencode");
    mkdirSync(configured, { recursive: true });
    writeFileSync(join(configured, "service.json"), JSON.stringify({ env: { PARITY_SERVICE_ENV: "from service.json" } }));

    // The service, as the user's own `opencode` left it running.
    const registration = join(t.home, ".local", "state", "opencode", "service.json");
    const env = { HOME: t.home, PATH: "/usr/bin:/bin", PARITY_SANDBOX: sandbox };
    spawn(program, ["serve", "--service"], { env, stdio: "ignore", detached: true }).unref();
    while (!existsSync(registration)) await t.settle(25);
    const registered = () => JSON.parse(readFileSync(registration, "utf8"));
    const first = registered().pid;

    await t.connect();
    const config = { binaryPath: program, serverUrl: `http://127.0.0.1:${port}`, serverPassword: "parity-service" };
    await t.call(
      "saved",
      "server.updateSettings",
      { patch: { providerInstances: { opencode: { driver: "opencode", enabled: true, config } } } },
      { recorded: false },
    );
    await t.settle(1500);
    const look = async (label) => {
      const asked = { instanceId: "opencode", omitProviders: true };
      const answer = await t.call(`${label}: asked`, "server.refreshProviders", asked, { recorded: false });
      t.record(label, entry(answer.value));
    };
    await look("before the update");

    const updated = await t.call("update", "server.updateProvider", { provider: "opencode", instanceId: "opencode" }, { recorded: false });
    t.record("updated", entry(updated.value) ?? updated.exit);
    await look("after the update");
    const { version, pid } = registered();
    t.record("the registered service", { version, replaced: pid !== first });
    recordOpencode2(t);

    // The port is each side's own, and the settings file is compared.
    await t.call(
      "without the server",
      "server.updateSettings",
      { patch: { providerInstances: { opencode: { driver: "opencode", enabled: false, config: {} } } } },
      { recorded: false },
    );
  },
};
