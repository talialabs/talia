// Signing in to Claude, changing the account and signing out: each way a login
// can end, what a second start and a wrong answer get, and what happens to an
// agent that runs meanwhile.
import { execFileSync } from "node:child_process";

import { openThread, runIs, sendMessage, turnEnds } from "./shared/flows.mjs";

const instanceId = "claudeAgent";

/**
 * Forgets the state of the project before a turn. The run that is refused has
 * one or none: its snapshot is taken while the refusal is written.
 */
function forgetStart(project, ordinal) {
  const git = (...args) => execFileSync("git", args, { cwd: project, env: { PATH: process.env.PATH, HOME: project }, encoding: "utf8" });
  const refs = git("for-each-ref", "--format=%(refname)", "refs/t3").split("\n");
  for (const ref of refs) if (ref.endsWith(`/${ordinal}-start`)) git("update-ref", "-d", ref);
}

export default {
  title: "sign in to Claude",
  priority: 2,
  racing: { "provider-session.updated": "written by the session's own writer beside the events of the run that is stopped" },
  async run(t) {
    await t.connect();
    const states = await t.subscribe("sign-in states", "provider.auth.subscribe", { instanceId });
    await states.waitFor((state) => state.methods?.length > 0, "the ways to sign in");
    /** Until the state is in `phase` for the `count`th time, a repeated one counted once. */
    const reached = async (phase, count) => {
      const times = () =>
        states.items.filter((state, at) => state.phase === phase && states.items[at - 1]?.phase !== phase).length;
      await states.waitFor(() => times() >= count, `${phase} for the ${count}. time`);
      return states.items.findLast((state) => state.phase === phase);
    };
    const account = async (label) => {
      const { value } = await t.call(`${label}: the list`, "server.refreshProviders", { instanceId, omitProviders: true });
      if (!value) return;
      const config = await t.subscribe(label, "subscribeServerConfig", {}, { recorded: false });
      const { config: current } = await config.waitFor((item) => item.type === "snapshot", "the snapshot");
      const provider = current.providers.find((entry) => entry.instanceId === instanceId);
      t.record(label, { auth: provider.auth, status: provider.status, message: provider.message, canAuthenticate: provider.setup?.canAuthenticate });
      await config.close();
    };
    await account("the account before");

    // With an agent that has just answered and still runs.
    const { threadId, thread } = await openThread(t);
    /** Until the checkpoint of the turn is there: a message before that is queued. */
    const turnIsOver = (ordinal) =>
      thread.waitFor((item) => runIs("completed", ordinal)(item) && item.event.payload.checkpointId, `run ${ordinal} to have its checkpoint`);
    await sendMessage(t, threadId, "before", "PARITY hello");
    await turnIsOver(1);

    await t.call("start", "provider.auth.start", { instanceId, methodId: "console", callbackMode: "client" });
    const first = await reached("waiting", 1);
    const { flowId } = first;
    await t.call("start again", "provider.auth.start", { instanceId });
    await t.call("a code of another sign-in", "provider.auth.complete", { instanceId, flowId: "other", callbackUrl: "good-eve" });
    await t.call("a code of two words", "provider.auth.complete", { instanceId, flowId, callbackUrl: "good eve" });
    await t.call("an answer to nothing", "provider.auth.respond", {
      instanceId, flowId, interactionId: flowId, response: { type: "browser", action: "accept" },
    });
    await sendMessage(t, threadId, "during", "PARITY hello meanwhile");
    await turnEnds(thread, "failed", 2);
    await t.call("the code", "provider.auth.complete", { instanceId, flowId, callbackUrl: "  good-ada " });
    await reached("succeeded", 1);
    await account("the account after");
    await sendMessage(t, threadId, "after", "PARITY hello again");
    await turnIsOver(3);
    forgetStart(t.project, 2);

    // The browser is on this machine and comes back by itself.
    await t.call("start here", "provider.auth.start", { instanceId, callbackMode: "server" });
    const here = await reached("waiting", 2);
    await t.call("a code nobody asked for", "provider.auth.complete", { instanceId, flowId: here.flowId, callbackUrl: "good-eve" });
    t.releaseClaude();
    await reached("succeeded", 2);

    await t.call("start to cancel", "provider.auth.start", { instanceId, callbackMode: "client" });
    const cancelled = await reached("waiting", 3);
    await t.call("cancel another", "provider.auth.cancel", { instanceId, flowId });
    await t.call("cancel", "provider.auth.cancel", { instanceId, flowId: cancelled.flowId });
    await t.call("cancel again", "provider.auth.cancel", { instanceId, flowId: cancelled.flowId });

    for (const [at, code] of [[4, "bad-ada"], [5, "lost-ada"]]) {
      await t.call(`start for ${code}`, "provider.auth.start", { instanceId, methodId: "sso", callbackMode: "client" });
      const waiting = await reached("waiting", at);
      await t.call(`the code ${code}`, "provider.auth.complete", { instanceId, flowId: waiting.flowId, callbackUrl: code });
      await reached("failed", at - 3);
    }
    await account("the account after two failures");
    await t.call("start in an unknown way", "provider.auth.start", { instanceId, methodId: "carrier-pigeon" });
    await reached("failed", 3);
    await t.call("remove a way", "provider.auth.removeMethod", { instanceId, methodId: "console" });

    // Signing out ends a sign-in that is under way.
    await t.call("start before signing out", "provider.auth.start", { instanceId, callbackMode: "client" });
    await reached("waiting", 6);
    await t.call("sign out", "provider.auth.logout", { instanceId });
    await account("the account after signing out");

    for (const [method, input] of [
      ["start", {}],
      ["complete", { flowId, callbackUrl: "good-eve" }],
      ["cancel", { flowId }],
      ["logout", {}],
      ["removeMethod", { methodId: "console" }],
    ]) {
      await t.call(`${method} of nobody`, `provider.auth.${method}`, { instanceId: "nobody", ...input });
    }
    const nobody = await t.subscribe("states of nobody", "provider.auth.subscribe", { instanceId: "nobody" });
    await t.settle(300);
    await nobody.close();
    await thread.close();
    await states.close();
    t.record("what claude was asked", t.claudeLog().filter((entry) => entry.code || (entry.args?.[0] === "auth")).map(({ pid, ...entry }) => entry));
  },
};
