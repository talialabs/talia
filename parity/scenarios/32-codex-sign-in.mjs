// Signing in to Codex, for an account with a home of its own: with a code for
// another device, in the browser of this machine and with an API key. Each way
// it can fail, and that the first account keeps its login all the while.
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { openThread, runIs, sendMessage, turnEnds } from "./shared/flows.mjs";

const instanceId = "codex_work";

export default {
  title: "sign in to Codex",
  priority: 2,
  codex: true,
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run that is stopped" },
  async run(t) {
    const home = join(dirname(t.project), "home");
    const [shared, own] = [join(home, ".codex"), join(home, ".codex-work")];
    for (const folder of [shared, own]) mkdirSync(folder, { recursive: true });
    writeFileSync(join(shared, "auth.json"), "the first login");
    writeFileSync(join(shared, ".sqlite-maintenance.lock"), "");

    await t.connect();
    await t.call("add the account", "server.updateSettings", {
      patch: {
        providerInstances: {
          [instanceId]: { driver: "codex", enabled: true, config: { shadowHomePath: "~/.codex-work" } },
        },
      },
    });
    await t.settle(3000);
    const states = await t.subscribe("sign-in states", "provider.auth.subscribe", { instanceId });
    await states.waitFor((state) => state.methods?.length > 0, "the ways to sign in");
    const reached = async (phase, count) => {
      const times = () =>
        states.items.filter((state, at) => state.phase === phase && states.items[at - 1]?.phase !== phase).length;
      await states.waitFor(() => times() >= count, `${phase} for the ${count}. time`);
      return states.items.findLast((state) => state.phase === phase);
    };
    const accounts = async (label) => {
      for (const one of [instanceId, "codex"]) {
        await t.call(`${label}: the list for ${one}`, "server.refreshProviders", { instanceId: one, omitProviders: true });
      }
      const config = await t.subscribe(label, "subscribeServerConfig", {}, { recorded: false });
      const { config: current } = await config.waitFor((item) => item.type === "snapshot", "the snapshot");
      const provider = (id) => {
        const { auth, status, message, setup } = current.providers.find((entry) => entry.instanceId === id);
        return { auth, status, message, canAuthenticate: setup?.canAuthenticate };
      };
      const login = (folder) => (existsSync(join(folder, "auth.json")) ? readFileSync(join(folder, "auth.json"), "utf8") : null);
      t.record(label, { work: provider(instanceId), first: provider("codex"), logins: [login(own), login(shared)] });
      await config.close();
    };
    await accounts("the accounts before");

    const selection = { modelSelection: { ...t.model, instanceId } };
    const { threadId, thread } = await openThread(t);
    const turnIsOver = (ordinal) =>
      thread.waitFor((item) => runIs("completed", ordinal)(item) && item.event.payload.checkpointId, `run ${ordinal} to have its checkpoint`);
    await sendMessage(t, threadId, "before", "PARITY hello", selection);
    await turnIsOver(1);

    // On another device, while an agent has just answered and still runs.
    await t.call("start", "provider.auth.start", { instanceId, callbackMode: "client" });
    const { flowId } = await reached("waiting", 1);
    await t.call("start again", "provider.auth.start", { instanceId });
    await t.call("a page nobody asked for", "provider.auth.complete", { instanceId, flowId, callbackUrl: "http://localhost:1455/x" });
    await t.call("a key nobody asked for", "provider.auth.respond", {
      instanceId, flowId, interactionId: "deviceCode", response: { type: "credentials", values: { apiKey: "good" } },
    });
    t.endCodexLogin("ok");
    await reached("succeeded", 1);
    await accounts("the accounts after the device code");
    await sendMessage(t, threadId, "after", "PARITY hello again", selection);
    await turnIsOver(2);

    // The browser is on this machine.
    await t.call("start here", "provider.auth.start", { instanceId, methodId: "chatgpt", callbackMode: "server" });
    await reached("waiting", 2);
    t.endCodexLogin("ok");
    await reached("succeeded", 2);
    await accounts("the accounts after the browser");
    await t.call("start to cancel", "provider.auth.start", { instanceId, callbackMode: "server" });
    const cancelled = await reached("waiting", 3);
    await t.call("cancel", "provider.auth.cancel", { instanceId, flowId: cancelled.flowId });

    await t.call("start to fail", "provider.auth.start", { instanceId, callbackMode: "server" });
    await reached("waiting", 4);
    t.endCodexLogin("the person said no");
    await reached("failed", 1);
    const noCode = join(home, ".parity-no-device-code");
    writeFileSync(noCode, "");
    await t.call("start where no code is given", "provider.auth.start", { instanceId, callbackMode: "client" });
    await reached("failed", 2);
    rmSync(noCode);
    await t.call("start in an unknown way", "provider.auth.start", { instanceId, methodId: "carrier-pigeon" });
    await reached("failed", 3);

    const enter = (label, state, apiKey, interactionId = "apiKey") =>
      t.call(label, "provider.auth.respond", {
        instanceId, flowId: state.flowId, interactionId, response: { type: "credentials", values: { apiKey } },
      });
    await t.call("start with a key", "provider.auth.start", { instanceId, methodId: "apiKey" });
    const bad = await reached("waiting", 5);
    await enter("no key", bad, "  ");
    await enter("a key for something else", bad, "good", "deviceCode");
    await t.call("yes instead of a key", "provider.auth.respond", {
      instanceId, flowId: bad.flowId, interactionId: "apiKey", response: { type: "browser", action: "accept" },
    });
    await enter("a bad key", bad, "bad-key");
    await reached("failed", 4);
    await t.call("start with a key again", "provider.auth.start", { instanceId, methodId: "apiKey" });
    await enter("a good key", await reached("waiting", 6), " good-key ");
    await reached("succeeded", 3);
    await accounts("the accounts after the key");
    await t.call("remove a way", "provider.auth.removeMethod", { instanceId, methodId: "apiKey" });

    // Signing out ends a sign-in that is under way.
    await t.call("start before signing out", "provider.auth.start", { instanceId, callbackMode: "client" });
    await reached("waiting", 7);
    await t.call("sign out", "provider.auth.logout", { instanceId });
    await accounts("the accounts after signing out");
    await thread.close();
    await states.close();

    // Only of the ones that signed in or out: how often others look varies.
    const log = t.codexLog();
    const changed = new Set(log.filter((entry) => /^account\/log/.test(entry.method)).map((entry) => entry.pid));
    t.record(
      "what codex was asked",
      log.filter((entry) => changed.has(entry.pid) && entry.method).map(({ method, params }) => ({ method, params })),
    );
  },
};
