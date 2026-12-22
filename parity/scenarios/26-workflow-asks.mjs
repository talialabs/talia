import { join } from "node:path";

// A workflow that waits: asked and answered on the page, refused answers, a
// question through a restart, one cancelled, a sleep and questions that run out
// of time. `log` is a file of the sandbox: the step before the question writes
// to it, so a second run of the step shows.
const release = (log) => `import { appendFileSync } from "node:fs";

const { workflow, step, ask, sleep, wait, stop, title, webhook } = T3;

export default workflow(
  "release",
  {
    version: 1,
    payload: T3.WebhookRequest,
    triggers: [webhook("go", { key: (request) => request.query })],
    asks: { ship: "Ship it?" },
  },
  Effect.fn(function* (request) {
    const what = request.body;
    yield* title(\`Release \${what}\`);
    const notes = yield* step("notes", { returns: Schema.String }, Effect.sync(() => {
      appendFileSync(${JSON.stringify(log)}, what + "\\n");
      return "3 fixes";
    }));
    if (what === "sleep") {
      yield* sleep("rest", "3 seconds");
      return "rested";
    }
    if (what === "wait") {
      const signalled = yield* wait("go", { returns: Schema.Struct({ ok: Schema.Boolean }), timeout: "2 seconds" });
      return Option.isNone(signalled) ? "nothing came" : "came";
    }
    const answer = yield* ask("ship", {
      kind: "ship",
      title: \`Ship \${what}? \${notes}\`,
      choices: ["Ship", { value: "Hold", description: "Not yet", requireReason: true }],
      data: { notes },
      links: [{ label: "Notes", url: "https://example.com/notes" }],
      ...(what === "late" ? { timeout: "2 seconds" } : {}),
    });
    if (Option.isNone(answer)) return yield* stop("nobody answered");
    if (answer.value.choice !== "Ship") return yield* stop(answer.value.reason);
    return { shipped: what, reason: answer.value.reason ?? null };
  }),
);
`;

export default {
  title: "workflow runs that ask, wait and sleep",
  priority: 2,
  covers: ["rpc:workflows.answer"],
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
    const statusOf = (runId) =>
      t.database("SELECT status FROM workflow_runs WHERE run_id = ?", runId)[0]?.status;
    const reaches = (runId, status) => until(() => statusOf(runId) === status, `${status} of ${runId}`);
    const asks = (runId) =>
      until(
        () => t.database("SELECT 1 FROM workflow_waits WHERE run_id = ?", runId).length > 0,
        `the question of ${runId}`,
      );
    const get = (label, runId) => t.call(label, "workflows.get", { runId });

    await t.call("switch on", "server.updateSettings", { patch: { workflowsEnabled: true } });
    const source = release(join(t.project, "asked.log"));
    await t.call("save", "workflows.saveDefinition", { name: "release.ts", source });
    const token = await until(
      () => t.database("SELECT token FROM workflow_hooks WHERE hook_id = 'wf-release.go'")[0]?.token,
      "the hook",
    );
    const start = async (what) => {
      const answer = await t.http(`start ${what}`, {
        method: "POST",
        path: `/api/hooks/wf-release.go/${token}?k-${what}`,
        body: what,
        headers: { "content-type": "text/plain" },
        auth: false,
      });
      return answer.body?.runId;
    };
    const answer = (label, runId, choice, reason) =>
      t.call(label, "workflows.answer", {
        runId,
        name: "ship",
        choice,
        ...(reason === undefined ? {} : { reason }),
      });

    const shipped = await start("tonight");
    await asks(shipped);
    await reaches(shipped, "waiting");
    await get("asking", shipped);
    await answer("a choice that is none", shipped, "Maybe");
    await answer("a choice without its reason", shipped, "Hold");
    await answer("no such question", "nope", "Ship");
    await answer("ship", shipped, "Ship");
    await reaches(shipped, "completed");
    await get("shipped", shipped);
    await answer("answered already", shipped, "Hold", "too late");

    const held = await start("monday");
    await asks(held);
    await t.restart();
    await t.connect();
    await asks(held);
    await reaches(held, "waiting");
    await get("still asking after a restart", held);
    await answer("hold", held, "Hold", "a red build");
    await reaches(held, "stopped");
    await get("held", held);

    const cancelled = await start("never");
    await asks(cancelled);
    await t.call("cancel while it asks", "workflows.cancel", { runId: cancelled, reason: "not now" });
    await reaches(cancelled, "cancelled");
    await get("cancelled", cancelled);
    await answer("an answer to a cancelled run", cancelled, "Ship");

    for (const [what, status] of [
      ["sleep", "completed"],
      ["late", "stopped"],
      ["wait", "completed"],
    ]) {
      const run = await start(what);
      await reaches(run, status);
      await get(what, run);
    }
  },
};
