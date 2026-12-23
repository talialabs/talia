// Agent steps of a workflow: a thread of the step's own, one continued, and a
// turn that a restart stops, one that a resume starts and a cancel stops. A
// result asked for is not here: its corrections follow the turn at once, and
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
    const start = async (workflow) => {
      const token = await until(
        () => t.database("SELECT token FROM workflow_hooks WHERE hook_id = ?", `wf-${workflow}.go`)[0]?.token,
        `the hook of ${workflow}`,
      );
      const answer = await t.http(`start ${workflow}`, {
        method: "POST",
        path: `/api/hooks/wf-${workflow}.go/${token}?${workflow}`,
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

    const held = await start("holder");
    await reaches(held, "waiting", "agent held");
    const turns = () =>
      t.database(
        "SELECT r.status FROM orchestration_v2_projection_runs r JOIN workflow_steps s ON s.thread_id = r.thread_id WHERE s.run_id = ? ORDER BY r.ordinal",
        held,
      ).map((turn) => turn.status);
    await until(() => turns()[0] === "running", "the held turn");
    // A restart stops the turn, which pauses the run; resumed, the step asks again.
    await t.restart();
    await t.connect();
    await reaches(held, "paused");
    await t.call("resume the held", "workflows.resume", { runId: held });
    await reaches(held, "waiting", "agent held");
    await until(() => turns().at(-1) === "running", "the turn gone on with");
    await t.call("cancel the held", "workflows.cancel", { runId: held });
    await until(() => !["running", "starting", "preparing", "queued"].includes(turns().at(-1)), "the stop");
    await t.settle();
    await t.call("the cancelled run", "workflows.get", { runId: held });
  },
};
