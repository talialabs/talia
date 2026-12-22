// A Codex instance whose login the server keeps, as far as it goes without
// asking OpenAI for anything: the accounts that signed in once and whose
// registrations are saved, what another server needs to sign one of them in,
// and removing one that was never finished.
import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

const instanceId = "codex_managed";

export default {
  title: "ChatGPT accounts that the server keeps",
  priority: 2,
  codex: true,
  async run(t) {
    const folder = join(dirname(t.project), "base", "userdata", "secrets");
    const driver = "codex-chatgpt-registration";
    const hash = createHash("sha256").update(`${driver.length}:${driver}${instanceId}`).digest("hex");
    const file = join(folder, `provider-auth-${hash}.bin`);
    mkdirSync(folder, { recursive: true, mode: 0o700 });
    const known = { clientId: "oaiapp_known", subject: "user-1", email: "one@example.test", sharingEnabled: true };
    const profiles = [
      { ...known, connectionLabel: "Connection 1" },
      { clientId: "oaiapp_unfinished", connectionLabel: "Connection 2", redirectUri: "http://127.0.0.1:50000/auth/callback" },
      { clientId: "oaiapp_nameless", subject: "user-3", email: null },
    ];
    writeFileSync(file, JSON.stringify({ profiles, lastClientId: "oaiapp_unfinished" }), { mode: 0o600 });
    const saved = (label) =>
      t.record(label, { saved: JSON.parse(readFileSync(file, "utf8")), rights: (statSync(file).mode & 0o777).toString(8) });

    await t.connect();
    await t.call("add the account", "server.updateSettings", {
      patch: {
        providerInstances: { [instanceId]: { driver: "codex", enabled: true, config: { setupMode: "managed" } } },
      },
    });
    await t.settle(3000);
    const states = await t.subscribe("sign-in states", "provider.auth.subscribe", { instanceId });
    await states.waitFor((state) => Array.isArray(state.methods), "the accounts");

    const needed = (label, methodId, of = instanceId) =>
      t.call(label, "provider.chatgpt.reconnect-profile", { instanceId: of, methodId });
    await needed("what the last one needs", "chatgpt");
    await needed("what a named one needs", "chatgpt-profile:oaiapp_known");
    await needed("what a new one needs", "chatgpt-change-account");
    await needed("what one that is gone needs", "chatgpt-profile:oaiapp_gone");
    await needed("an account of codex's own", "chatgpt", "codex");
    await needed("no instance", "chatgpt", "nobody");

    const remove = (label, methodId) => t.call(label, "provider.auth.removeMethod", { instanceId, methodId });
    await remove("remove one that was used", "chatgpt-profile:oaiapp_known");
    await remove("remove one that was never finished", "chatgpt-profile:oaiapp_unfinished");
    await remove("remove it again", "chatgpt-profile:oaiapp_unfinished");
    saved("the accounts that are left");
    await t.call("sign out", "provider.auth.logout", { instanceId });
    saved("the accounts after signing out");
    await states.close();
  },
};
