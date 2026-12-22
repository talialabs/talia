import { join } from "node:path";

// Workflows that run, started by their webhook: to the end, stopped, skipped,
// paused by a failing step and resumed, through a restart and cancelled.
// `marker` is a file of the sandbox: the step "stuck" never ends the first time
// and ends the second, after a restart.
const release = (marker) => `import { existsSync, writeFileSync } from "node:fs";

const { workflow, step, stop, skip, title, tags, subject, webhook } = T3;

const stuck = Effect.suspend(() => {
  if (existsSync(${JSON.stringify(marker)})) return Effect.succeed("after a restart");
  writeFileSync(${JSON.stringify(marker)}, "");
  return Effect.never;
});

let tries = 0;

export default workflow(
  "release",
  {
    version: 1,
    payload: T3.WebhookRequest,
    triggers: [webhook("go", { key: (request) => request.query })],
    onEnd: (_payload, end) => Effect.log(end.outcome),
  },
  Effect.fn(function* (request) {
    const what = request.body;
    if (what === "break") throw new Error("broken outside a step");
    yield* title(\`Release \${what}\`);
    yield* tags(["a", "b", "a"]);
    yield* subject("https://example.com/pr/1");
    if (what === "skip") return yield* skip("not ours");
    if (what === "stop") return yield* stop("enough");
    const one = yield* step("one", { returns: Schema.Number, retry: { times: 1 } }, Effect.succeed(1));
    const two = yield* step.try("two", { returns: Schema.String }, Effect.die(new Error("no two")));
    if (what === "fail") {
      yield* step(
        "flaky",
        { returns: Schema.String },
        Effect.suspend(() => (++tries < 2 ? Effect.fail(new Error("not yet")) : Effect.succeed("now"))),
      );
    }
    if (what === "twice") yield* step("one", { returns: Schema.Number }, Effect.succeed(2));
    if (what === "hold") yield* step("long", { returns: Schema.Void }, Effect.sleep("4 seconds"));
    if (what === "stuck") yield* step("stuck", { returns: Schema.String }, stuck);
    return { one, two: two.outcome, note: "x".repeat(what === "long" ? 3000 : 1) };
  }),
);
`;

export default {
  title: "workflow runs started by a webhook",
  priority: 2,
  covers: [
    "rpc:workflows.get",
    "rpc:workflows.resume",
    "rpc:workflows.cancel",
    "rpc:workflows.saveDefinition",
  ],
  async run(t) {
    await t.connect();
    const until = async (read, what) => {
      for (let turn = 0; turn < 1200; turn++) {
        const found = read();
        if (found) return found;
        await t.settle(25);
      }
      throw new Error(`${what} never came`);
    };
    const statusOf = (runId) =>
      t.database("SELECT status FROM workflow_runs WHERE run_id = ?", runId)[0]?.status;
    const reaches = (runId, status) => until(() => statusOf(runId) === status, `${status} of ${runId}`);
    const stepAt = (runId, name, attempts) =>
      until(
        () =>
          t.database(
            "SELECT 1 FROM workflow_steps WHERE run_id = ? AND name = ? AND status = 'running' AND attempts = ?",
            runId,
            name,
            attempts,
          ).length > 0,
        `try ${attempts} of ${name}`,
      );
    const get = (label, runId) => t.call(label, "workflows.get", { runId });

    await t.call("switch on", "server.updateSettings", { patch: { workflowsEnabled: true } });
    const source = release(join(t.project, "stuck.marker"));
    await t.call("save", "workflows.saveDefinition", { name: "release.ts", source });
    const token = await until(
      () => t.database("SELECT token FROM workflow_hooks WHERE hook_id = 'wf-release.go'")[0]?.token,
      "the hook",
    );
    const deliver = async (label, what, key, hook = `wf-release.go/${token}`, method = "POST") => {
      const answer = await t.http(label, {
        method,
        path: `/api/hooks/${hook}?${key}`,
        ...(method === "GET" ? {} : { body: what }),
        headers: { "content-type": "text/plain" },
        auth: false,
      });
      return answer.body?.runId;
    };

    await deliver("a wrong token", "x", "k0", "wf-release.go/nope");
    await deliver("an unknown hook", "x", "k0", `wf-release.other/${token}`);

    const done = await deliver("start", "ship", "k1");
    await reaches(done, "completed");
    await get("completed", done);
    await deliver("the same key again", "ship", "k1");

    const long = await deliver("a long result", "long", "k2");
    await reaches(long, "completed");
    await get("a long result, read", long);

    for (const what of ["stop", "skip"]) {
      const run = await deliver(`start to ${what}`, what, `k-${what}`);
      await reaches(run, what === "stop" ? "stopped" : "skipped");
      await get(what, run);
    }

    for (const what of ["twice", "break"]) {
      const run = await deliver(`start ${what}`, what, `k-${what}`);
      await reaches(run, "paused");
      await get(`paused by ${what}`, run);
      await t.call(`cancel ${what}`, "workflows.cancel", { runId: run });
      await reaches(run, "cancelled");
    }

    const failing = await deliver("start to fail", "fail", "k3");
    await reaches(failing, "paused");
    await get("paused", failing);
    await t.call("resume", "workflows.resume", { runId: failing });
    await reaches(failing, "completed");
    await get("resumed", failing);
    await t.call("resume an ended run", "workflows.resume", { runId: failing });
    await t.call("cancel an ended run", "workflows.cancel", { runId: failing, reason: "late" });
    await get("still completed", failing);
    await t.call("cancel no run", "workflows.cancel", { runId: "nope" });

    const held = await deliver("start to hold", "hold", "k4");
    await stepAt(held, "long", 1);
    await t.call("cancel while a step runs", "workflows.cancel", { runId: held, reason: "enough waiting" });
    await reaches(held, "cancelled");
    await until(
      () =>
        t.database("SELECT 1 FROM workflow_steps WHERE run_id = ? AND name = 'onEnd' AND status = 'completed'", held)
          .length > 0,
      "the cleanup",
    );
    await get("cancelled", held);

    const stuck = await deliver("start to restart in a step", "stuck", "k5");
    await stepAt(stuck, "stuck", 1);
    await t.restart();
    await t.connect();
    await reaches(stuck, "completed");
    await get("completed after a restart", stuck);
  },
};
