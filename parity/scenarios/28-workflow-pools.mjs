import { writeFileSync } from "node:fs";
import { join } from "node:path";

// Places in pools: `within` and a workflow's `concurrency`. Who is let in and
// in which order, what a queued run says, a pause that gives its place up and a
// resume that takes it back, and a restart while runs queue. `log` is a file of
// the sandbox that each step writes to; `fixed` is made once a step may work.
const pools = (log, fixed) => `import { appendFileSync, existsSync } from "node:fs";

const { workflow, step, ask, signal, within, stop, title, webhook } = T3;

const note = (text) => Effect.sync(() => appendFileSync(${JSON.stringify(log)}, text + "\\n"));
const keyed = (name) => webhook(name, { key: (request) => request.query });

/** Asks, then works; told to fail, it fails until the file is there. */
const work = Effect.fn(function* (who) {
  yield* step("in", { returns: Schema.Void }, note("in " + who));
  const answer = yield* ask("go", { title: "Go?", choices: ["ok", "fail"] });
  const choice = Option.isNone(answer) ? "none" : answer.value.choice;
  yield* step("work", { returns: Schema.Void }, Effect.suspend(() =>
    choice === "fail" && !existsSync(${JSON.stringify(fixed)}) ? Effect.fail(new Error("not yet")) : note("work " + who),
  ));
  return choice;
});

export default [
  workflow(
    "lock",
    { version: 1, payload: T3.WebhookRequest, triggers: [keyed("go")], resumeAfter: [] },
    Effect.fn(function* (request) {
      yield* title("Lock " + request.body);
      return yield* within("builders", { limit: 1 }, work(request.body));
    }),
  ),
  workflow(
    "single",
    { version: 1, payload: T3.WebhookRequest, triggers: [keyed("go")], concurrency: 1 },
    Effect.fn(function* (request) {
      return yield* work(request.body);
    }),
  ),
  workflow(
    "nested",
    { version: 1, payload: T3.WebhookRequest, triggers: [keyed("go")], concurrency: 2, resumeAfter: [] },
    Effect.fn(function* (request) {
      if (request.body === "own") return yield* within("nested", { limit: 1 }, note("never"));
      yield* within("twice", { limit: 3 }, note("once"));
      yield* within("twice", { limit: 3 }, note("again"));
      return yield* within("twice", { limit: 3 }, within("twice", { limit: 3 }, note("never")));
    }),
  ),
  workflow(
    "poke",
    { version: 1, payload: T3.WebhookRequest, triggers: [keyed("go")], resumeAfter: [] },
    Effect.fn(function* (request) {
      yield* step("poke", { returns: Schema.Json }, signal({ runId: request.body, wait: "@pool:builders" }, null));
    }),
  ),
];
`;

export default {
  title: "workflow runs that queue for places in pools",
  priority: 2,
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
    const get = (label, runId) => t.call(label, "workflows.get", { runId });

    await t.call("switch on", "server.updateSettings", { patch: { workflowsEnabled: true } });
    const fixed = join(t.project, "fixed");
    await t.call("save", "workflows.saveDefinition", {
      name: "pools.ts",
      source: pools(join(t.project, "pools.log"), fixed),
    });
    const tokens = {};
    for (const workflow of ["lock", "single", "nested", "poke"]) {
      tokens[workflow] = await until(
        () => t.database("SELECT token FROM workflow_hooks WHERE hook_id = ?", `wf-${workflow}.go`)[0]?.token,
        `the hook of ${workflow}`,
      );
    }
    const start = async (workflow, what) => {
      const answer = await t.http(`start ${workflow} ${what.slice(0, 5)}`, {
        method: "POST",
        path: `/api/hooks/wf-${workflow}.go/${tokens[workflow]}?k-${workflow}-${what}`,
        body: what,
        headers: { "content-type": "text/plain" },
        auth: false,
      });
      return answer.body?.runId;
    };
    const choose = (runId, choice) => t.call(`answer ${choice}`, "workflows.answer", { runId, name: "go", choice });

    const a = await start("lock", "a");
    await reaches(a, "waiting", "go");
    const b = await start("lock", "b");
    await reaches(b, "waiting", "queue builders");
    const c = await start("lock", "c");
    await reaches(c, "waiting", "queue builders");
    await get("first in", a);
    await get("second in line", b);
    await get("third in line", c);

    const poked = await start("poke", b);
    await reaches(poked, "paused");
    await get("a signal to a queued step", poked);

    await t.restart();
    await t.connect();
    await reaches(b, "waiting", "queue builders");
    await get("second, after a restart", b);

    // A pause gives the place to the next in line.
    await choose(a, "fail");
    await reaches(a, "paused");
    await reaches(b, "waiting", "go");
    await get("paused, out of the pool", a);
    await get("third moved up", c);

    // Resumed, it goes ahead of those who queue.
    writeFileSync(fixed, "");
    await t.call("resume", "workflows.resume", { runId: a });
    await reaches(a, "waiting", "queue builders");
    await get("back in line", a);
    await get("third, behind it", c);

    await t.restart();
    await t.connect();
    await reaches(a, "waiting", "queue builders");
    await choose(b, "ok");
    await reaches(b, "completed");
    await reaches(a, "completed");
    await reaches(c, "waiting", "go");
    await get("done with its place back", a);
    await get("third, let in", c);
    await t.call("cancel the one inside", "workflows.cancel", { runId: c });
    await reaches(c, "cancelled");

    const d = await start("single", "d");
    await reaches(d, "waiting", "go");
    const e = await start("single", "e");
    await reaches(e, "waiting", "queue single");
    await get("queued by concurrency", e);
    await t.call("cancel the first", "workflows.cancel", { runId: d });
    await reaches(e, "waiting", "go");
    await get("let in by a cancel", e);
    await choose(e, "ok");
    await reaches(e, "completed");
    await get("single, done", e);

    for (const what of ["own", "within"]) {
      const run = await start("nested", what);
      await reaches(run, "paused");
      await get(`nested ${what}`, run);
    }

    await t.call("the list", "workflows.counts", {});
  },
};
