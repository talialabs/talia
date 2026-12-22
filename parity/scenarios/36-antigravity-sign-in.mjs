// Signing in to Antigravity with the code Google's page shows: refused and
// taken codes, another account while a thread runs, and signing out, also in the
// chat.
import { dirname, join } from "node:path";
import { writeFileSync } from "node:fs";

import { antigravity } from "./shared/antigravity.mjs";
import { openThread, runIs, sendMessage } from "./shared/flows.mjs";

const instanceId = "antigravity";

export default {
  ...antigravity,
  title: "sign in to Antigravity",
  priority: 2,
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run that is stopped" },
  async run(t) {
    writeFileSync(join(dirname(t.project), "home", ".parity-agy-signed-out"), "");
    await t.connect();
    await t.settle(3000);
    const states = await t.subscribe("sign-in states", "provider.auth.subscribe", { instanceId });
    await states.waitFor(() => true, "the state before");
    const reached = async (phase, count) => {
      const times = () =>
        states.items.filter((state, at) => state.phase === phase && states.items[at - 1]?.phase !== phase).length;
      await states.waitFor(() => times() >= count, `${phase} for the ${count}. time`);
      return states.items.findLast((state) => state.phase === phase);
    };
    const account = async (label) => {
      await t.call(`${label}: the list`, "server.refreshProviders", { instanceId, omitProviders: true });
      const config = await t.subscribe(label, "subscribeServerConfig", {}, { recorded: false });
      const { config: current } = await config.waitFor((item) => item.type === "snapshot", "the snapshot");
      const { auth, status, message, setup, models, slashCommands, supportedRuntimeModes } = current.providers.find(
        (entry) => entry.instanceId === instanceId,
      );
      t.record(label, {
        auth, status, message, canAuthenticate: setup?.canAuthenticate, models, slashCommands, supportedRuntimeModes,
      });
      await config.close();
    };
    const enter = (label, state, code, interactionId = state.flowId) =>
      t.call(label, "provider.auth.respond", {
        instanceId, flowId: state.flowId, interactionId, response: { type: "credentials", values: { code } },
      });

    await t.call("start", "provider.auth.start", { instanceId, callbackMode: "client" });
    const first = await reached("waiting", 1);
    await t.call("start again", "provider.auth.start", { instanceId });
    await enter("two words", first, "two words");
    await enter("a code for something else", first, "4/good", "deviceCode");
    await t.call("an address nobody asked for", "provider.auth.complete", {
      instanceId, flowId: first.flowId, callbackUrl: "https://antigravity.google/oauth-callback?state=x&code=4/good",
    });
    await enter("a bad code", first, "4/bad");
    await reached("failed", 1);
    await t.call("start after that", "provider.auth.start", { instanceId, callbackMode: "server" });
    await enter("a good code", await reached("waiting", 2), " 4/good ");
    await reached("succeeded", 1);
    await account("the account after the code");

    const { threadId, thread } = await openThread(t);
    const turnIsOver = (ordinal) =>
      thread.waitFor((item) => runIs("completed", ordinal)(item) && item.event.payload.checkpointId, `run ${ordinal} to have its checkpoint`);
    await sendMessage(t, threadId, "before", "PARITY hello");
    await turnIsOver(1);
    await t.call("start to change", "provider.auth.start", { instanceId });
    const changing = await reached("waiting", 3);
    await t.call("cancel", "provider.auth.cancel", { instanceId, flowId: changing.flowId });
    await t.call("cancel again", "provider.auth.cancel", { instanceId, flowId: changing.flowId });
    await sendMessage(t, threadId, "after", "PARITY hello again");
    await turnIsOver(2);
    await t.settle();
    // Typed into the chat it is for the server, which ends the live session.
    await sendMessage(t, threadId, "sign out", "/logout");
    await thread.waitFor(runIs("completed", 3), "run 3 to be over");
    await account("the account after signing out in the chat");
    await t.call("start once more", "provider.auth.start", { instanceId, callbackMode: "server" });
    await enter("a good code once more", await reached("waiting", 4), "4/good");
    await reached("succeeded", 2);
    await t.settle();

    await t.call("remove a way", "provider.auth.removeMethod", { instanceId, methodId: "oauth-personal" });
    await t.call("start before signing out", "provider.auth.start", { instanceId });
    await reached("waiting", 5);
    await t.call("sign out", "provider.auth.logout", { instanceId });
    await account("the account after signing out");
    await thread.close();
    await states.close();

    // talia looks once by itself whether somebody is signed in, in a folder of its own.
    const log = t.claudeLog().filter((entry) => entry.agy);
    const own = new Set(log.filter((entry) => entry.cwd?.endsWith("/talia-probe")).map((entry) => entry.pid));
    const temporary = (value) => (typeof value === "string" ? value.replace(/^\/.*antigravity-setup-\w+$/, "a folder of its own") : value);
    t.record(
      "what agy was asked",
      log
        .filter((entry) => !own.has(entry.pid) && (entry.code || entry.method || entry.args))
        .map(({ code, method, params, args }) => ({
          code, method, login: args?.includes("--login"), params: params && JSON.parse(JSON.stringify(params, (_, value) => temporary(value))),
        })),
    );
  },
};
