// A server the agent started in a process group of its own, as a dev server a
// tool left running, keeps the agent's session while it listens: closing the
// idle session would kill it (`hasListeningAgentServerFor` of
// ProviderSessionManager.ts). It waits past the two minutes an idle session is
// given.
import { readFileSync } from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";

import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

const listens = (port) =>
  new Promise((done) => {
    const socket = connect(port, "127.0.0.1");
    socket.once("connect", () => done(true)).once("error", () => done(false));
    socket.once("close", () => socket.destroy());
  });

export default {
  title: "an agent's server keeps its idle session",
  priority: 2,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "serve", "PARITY SERVE a page");
    await turnEnds(thread, "completed", 1);
    await thread.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
    // The fake writes it beside its log, which is beside the home.
    const port = Number(readFileSync(join(t.home, "..", "claude.log.port"), "utf8"));
    t.record("the server listens after the turn", await listens(port));
    await t.settle(150_000);
    t.record("the server still listens after the idle time", await listens(port));
    t.record(
      "the session after the idle time",
      t.database("SELECT event_type FROM orchestration_v2_events WHERE event_type LIKE 'provider-session.%' ORDER BY sequence").map((row) => row.event_type),
    );
  },
};
