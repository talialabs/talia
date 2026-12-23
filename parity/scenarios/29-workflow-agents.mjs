// Agent steps of a workflow: a thread of the step's own, one continued, a turn
// that a restart stops and the server goes on with, and one that a cancel
// stops. A result asked for is not here: its corrections follow the turn at once, and
// whether one queues behind the turn's saving is how fast the server is.
import { createProject } from "./shared/flows.mjs";

const agents = (project, model) => `const { workflow, agent, sleep, webhook } = T3;

const keyed = [webhook("go", { key: (request) => request.query })];

export default [
  workflow(
    "helper",
    { version: 1, payload: T3.WebhookRequest, triggers: keyed, resumeAfter: [] },
    Effect.fn(function* () {
      const first = yield* agent("first", {
        project: ${JSON.stringify(project)},
        model: ${JSON.stringify(model)},
        brief: "PARITY RUN the first",
      });
      // A turn's end is saved after the turn: a message sent before that queues behind it, and
      // which of the two comes first is how fast the server is.
      yield* sleep("saved", "4 seconds");
      const second = yield* agent("second", { thread: first.thread, brief: "PARITY RUN the second" });
      return { first: first.value, second: second.value };
    }),
  ),
  workflow(
    "holder",
    { version: 1, payload: T3.WebhookRequest, triggers: keyed, resumeAfter: [] },
    Effect.fn(function* () {
      yield* agent("held", { project: ${JSON.stringify(project)}, brief: "PARITY HOLD on" });
    }),
  ),
];
`;

export default {
  title: "workflow steps that agents do",
  priority: 2,
  codex: true,
  covers: [],
  // The adapter says the resume is over as it says anything else, and the server writes
  // that from its own loop (ProviderSessionManager.ts `persistProviderSessionUpdate`)
  // while the turn's start stores its batch (ProviderTurnStartService.ts). Upstream has
  // written it before that batch and after it.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  async run(t) {
    await t.connect();
    const until = async (read, what) => {
      for (let turn = 0; turn < 1600; turn++) {
        const found = read();
        if (found) return found;
        await t.settle(25);
      }
      throw new Error(`${what} never came`);
    };
    const row = (runId) => t.database("SELECT status, detail FROM workflow_runs WHERE run_id = ?", runId)[0];
    const reaches = (runId, status, detail) =>
      until(
        () => row(runId)?.status === status && (detail === undefined || row(runId).detail === detail),
        `${status} ${detail ?? ""} of ${runId}`,
      );

    await createProject(t, "project", { defaultModelSelection: t.model });
    await t.call("switch on", "server.updateSettings", { patch: { workflowsEnabled: true } });
    await t.call("save", "workflows.saveDefinition", { name: "agents.ts", source: agents(t.project, t.model) });
    const start = async (workflow, key = workflow) => {
      const token = await until(
        () => t.database("SELECT token FROM workflow_hooks WHERE hook_id = ?", `wf-${workflow}.go`)[0]?.token,
        `the hook of ${workflow}`,
      );
      const answer = await t.http(`start ${workflow}`, {
        method: "POST",
        path: `/api/hooks/wf-${workflow}.go/${token}?${key}`,
        body: workflow,
        headers: { "content-type": "text/plain" },
        auth: false,
      });
      return answer.body?.runId;
    };

    const helped = await start("helper");
    await reaches(helped, "completed");
    await t.settle();
    await t.call("the run its agents did", "workflows.get", { runId: helped });

    // The command a held turn waits in: a turn that is only just running has not said
    // everything yet, and what a stop finds saved would be how fast the server is.
    // Preparing the workspace is a running command too, before the turn: by its title
    // alone, a stop that came then found upstream without a turn and talia with one.
    const holds = (runId) =>
      t.database(
        "SELECT 1 FROM orchestration_v2_projection_turn_items i JOIN workflow_steps s ON s.thread_id = i.thread_id WHERE s.run_id = ? AND i.type = 'command_execution' AND i.status = 'running' AND i.payload_json LIKE '%sleep 600%'",
        runId,
      ).length > 0;
    const hold = async (key) => {
      const runId = await start("holder", key);
      await reaches(runId, "waiting", "agent held");
      await until(() => holds(runId), "the held turn");
      await t.settle();
      return runId;
    };

    // A restart stops the turn and the server goes on with it: the step follows.
    const restarted = await hold("restarted");
    await t.restart();
    await t.connect();
    await reaches(restarted, "completed");
    await t.settle();
    await t.call("the run a restart went through", "workflows.get", { runId: restarted });

    const held = await hold("cancelled");
    await t.call("cancel the held", "workflows.cancel", { runId: held });
    await until(() => !holds(held), "the stop");
    await t.settle();
    await t.call("the cancelled run", "workflows.get", { runId: held });
  },
};
