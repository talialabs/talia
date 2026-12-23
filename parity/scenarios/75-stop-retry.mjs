// A Stop from an agent's tool while a Retry of a stopped preparation waits for
// its folder. Upstream calls the retry off for every `thread.stop`, whoever
// sends it, and not for the interrupt of a run.
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createProject, createThread, sendMessage, threadPayload, turnIsKept } from "./shared/flows.mjs";

export default {
  title: "an agent's Stop and a retry that waits",
  priority: 2,
  // Two threads' sessions are written by their own writers.
  racing: { "provider-session.updated": "written by the session's own writer beside the events of a turn" },
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const agentId = await createThread(t, projectId, { name: "agent" });
    const agent = await t.subscribe("watch the agent", "orchestration.subscribeThread", threadPayload(agentId), {
      recorded: false,
    });
    const hooks = join(t.project, ".git", "hooks");
    mkdirSync(hooks, { recursive: true });
    const until = async (marker) => {
      for (let waited = 0; !existsSync(marker) && waited < 200; waited++) await t.settle(100);
      if (!existsSync(marker)) throw new Error(`${marker} never came`);
    };

    let turns = 0;
    for (const [name, more] of [["stopped", { stop: true }], ["interrupted", {}]]) {
      const marker = (what) => join(t.project, ".git", `${what}-${name}`);
      const [checkedOut, deleting, go] = ["checked-out", "deleting", "go"].map(marker);
      // The checkout never ends, so the preparation can be stopped in it.
      writeFileSync(
        join(hooks, "post-checkout"),
        `#!/bin/sh
[ -e "${checkedOut}" ] && exit 0
touch "${checkedOut}"
exec sleep 60
`,
        { mode: 0o755 },
      );
      // What the Stop takes back is held at the branch until the scenario lets go.
      writeFileSync(
        join(hooks, "reference-transaction"),
        `#!/bin/sh
[ "$1" = prepared ] || exit 0
while read -r old new ref; do
  if [ "$ref $new" = "refs/heads/parity/${name} 0000000000000000000000000000000000000000" ]; then
    touch "${deleting}"
    while [ ! -e "${go}" ]; do sleep 0.1; done
  fi
done
`,
        { mode: 0o755 },
      );

      const threadId = t.id(name);
      await t.call(`launch ${name}`, "orchestration.launchThread", {
        commandId: t.id(`launch-${name}`),
        creationSource: "web",
        threadId,
        projectId,
        title: "Say hello",
        modelSelection: t.model,
        runtimeMode: "full-access",
        interactionMode: "default",
        workspaceStrategy: { type: "worktree", baseRef: "main", branch: `parity/${name}` },
        initialMessage: { messageId: t.id(`message-${name}`), text: "PARITY hello", attachments: [] },
      }, { recorded: false });
      await until(checkedOut);
      await t.dispatch(`stop the preparation of ${name}`, {
        type: "thread.stop",
        commandId: t.id(`stop-${name}`),
        threadId,
      });
      await until(deleting);

      // It waits until the stopped preparation has given the folder up.
      const retried = t.call(`retry ${name}`, "orchestration.dispatchCommand", {
        type: "prepared-run.retry",
        commandId: t.id(`retry-${name}`),
        threadId,
        runId: `run:thread:${encodeURIComponent(threadId)}:ordinal:1`,
      }, { recorded: false });
      await t.settle(500);
      await sendMessage(t, agentId, `call-${name}`, `PARITY CALL t3_thread_interrupt ${JSON.stringify({ threadId, ...more })}`);
      await turnIsKept(agent, "completed", ++turns);
      writeFileSync(go, "");
      const outcome = await retried;
      if (outcome.ok) {
        // The retry's run goes to its end before anything else happens.
        const thread = await t.subscribe(`watch ${name}`, "orchestration.subscribeThread", threadPayload(threadId), {
          recorded: false,
        });
        await turnIsKept(thread, "completed", 1);
        await thread.close();
      }
      await t.settle(2000);
      t.record(`the retry of ${name}`, { accepted: outcome.ok, failure: outcome.ok ? null : outcome.exit });
      t.record(
        `the run of ${name}`,
        t.database("select status from orchestration_v2_projection_runs where thread_id = ?", threadId),
      );
    }
    await agent.close();
  },
};
