// What starts a run at a time: `every` and `daily`. The rows that keep each
// trigger's next time, a restart before one is due, the run it starts, and a
// trigger taken out of its file. It waits the one minute `every` allows.
const times = (triggers) => `const { workflow, every, daily, Tick } = T3;

export default [
  workflow(
    "ticker",
    { version: 1, payload: Tick, triggers: [${triggers}] },
    Effect.fn(function* () {
      return "ticked";
    }),
  ),
  workflow(
    "nightly",
    { version: 1, payload: Tick, triggers: [daily("9:00"), daily("23:30", { weekdays: [3, 1] })] },
    Effect.fn(function* () {}),
  ),
];
`;

export default {
  title: "workflow runs started at a time",
  priority: 3,
  covers: [],
  async run(t) {
    await t.connect();
    const until = async (read, what, turns = 200) => {
      for (let turn = 0; turn < turns; turn++) {
        const found = read();
        if (found) return found;
        await t.settle(500);
      }
      throw new Error(`${what} never came`);
    };
    const kept = () =>
      t.database("SELECT trigger_id FROM workflow_triggers ORDER BY trigger_id").map((row) => row.trigger_id);

    await t.call("switch on", "server.updateSettings", { patch: { workflowsEnabled: true } });
    await t.call("save", "workflows.saveDefinition", { name: "times.ts", source: times('every("1 minute")') });
    await until(() => kept().length === 3, "the three triggers");
    t.record("the triggers kept", kept());
    const lists = await t.subscribe("lists", "workflows.subscribe", { changes: true });
    const names = (item) => (item.workflows ?? []).map((workflow) => workflow.name).join();
    await lists.waitFor((item) => names(item) === "nightly,ticker", "the workflows with their triggers");
    await lists.close();

    await t.restart();
    await t.connect();
    const run = await until(
      () => t.database("SELECT run_id FROM workflow_runs WHERE status = 'completed'")[0]?.run_id,
      "the run of the tick",
    );
    await t.call("the run", "workflows.get", { runId: run });

    await t.call("take the interval out", "workflows.saveDefinition", { name: "times.ts", source: times("") });
    await until(() => kept().length === 2, "two triggers");
    t.record("the triggers left", kept());
  },
};
