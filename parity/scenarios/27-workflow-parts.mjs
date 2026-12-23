import { join } from "node:path";

// What the code of a step may do: signals sent before and after a wait opens,
// the store and its transactions, and other runs started, invoked, listed,
// withdrawn from and cancelled. `log` is a file of the sandbox: each step that
// runs writes to it, so a second run of one shows. A child writes to a file of
// its own: two that are started together run in whichever order.
const parts = (log) => `import { appendFileSync } from "node:fs";

const { workflow, step, ask, wait, invoke, start, signal, signalAll, store, runs, withdraw, cancel, stop, title, webhook } = T3;

const note = (text, of = "") => Effect.sync(() => appendFileSync(${JSON.stringify(log)} + of, text + "\\n"));
const counter = store.entry("t/count", Schema.Number);
const Sent = Schema.Struct({ n: Schema.Number });

const child = workflow(
  "child",
  { version: 1, payload: Schema.Struct({ what: Schema.String }), returns: Schema.String },
  Effect.fn(function* ({ what }) {
    yield* title(\`Child \${what}\`);
    yield* step("begun", { returns: Schema.Void }, note("child " + what, "." + what));
    if (what === "quick") return "done";
    const answer = yield* ask("ok", { title: "Go on?", choices: ["yes", "no"] });
    if (Option.isNone(answer)) return yield* stop("withdrawn");
    return answer.value.choice;
  }),
);

const listener = workflow(
  "listener",
  { version: 1, payload: Schema.Struct({ what: Schema.String }) },
  Effect.fn(function* ({ what }) {
    const first = yield* wait("first", { channel: what, returns: Sent });
    const second = yield* wait("second", { channel: what, returns: Sent });
    return [Option.getOrNull(first), Option.getOrNull(second)];
  }),
);

export default [
  child,
  listener,
  workflow(
    "parts",
    { version: 1, payload: T3.WebhookRequest, triggers: [webhook("go", { key: (request) => request.query })] },
    Effect.fn(function* (request, run) {
      const what = request.body;
      yield* title(\`Parts \${what}\`);
      if (what === "invoke") {
        const quick = yield* invoke("quick", child, { what: "quick" });
        const asked = yield* invoke("asked", child, { what: "asked" });
        return { quick, asked };
      }
      if (what === "signals") {
        const early = yield* step("early", { returns: Schema.Json }, Effect.gen(function* () {
          yield* note("early");
          const kept = yield* signal({ workflow: listener, channel: "news" }, { n: 1 });
          const same = yield* signal({ workflow: listener, channel: "news" }, { n: 1 }, { id: "fixed" });
          const again = yield* signal({ workflow: listener, channel: "news" }, { n: 1 }, { id: "fixed" });
          const none = yield* signalAll({ channel: "news" }, { n: 9 });
          const other = yield* start(listener, { what: "news" }, { key: "listener", subject: "https://example.com/issues/3" });
          return { kept, same, again, none, other };
        }));
        return early;
      }
      if (what === "store") {
        return yield* step("kept", { returns: Schema.Json }, Effect.gen(function* () {
          yield* note("kept");
          yield* counter.set(1);
          yield* store.transaction(Effect.gen(function* () {
            yield* counter.set(100);
            return yield* Effect.fail(new Error("no"));
          })).pipe(Effect.ignore);
          const two = yield* counter.update((held) => Option.getOrElse(held, () => 0) + 1);
          yield* store.entry("t/name", Schema.String).set("x");
          const gone = store.entry("t/gone", Schema.String);
          yield* gone.set("y");
          yield* gone.delete;
          const after = yield* gone.get;
          const all = yield* store.entries("t/", Schema.Json);
          return { two: Option.getOrNull(two), after: Option.getOrNull(after), all };
        }));
      }
      if (what === "misfit") {
        yield* step("bad", { returns: Schema.Json }, Effect.gen(function* () {
          yield* store.entry("t/name", Schema.String).set("x");
          return yield* store.entry("t/name", Schema.Number).get;
        }));
      }
      if (what === "others") {
        const found = yield* step("others", { returns: Schema.Json }, Effect.gen(function* () {
          yield* note("others");
          const one = yield* start(child, { what: "one" }, { key: "c/1" });
          const two = yield* start(child, { what: "two" }, { key: "c/2" });
          const again = yield* start(child, { what: "two" }, { key: "c/2" });
          return { one: one.runId, two: two.runId, again: again.runId };
        }));
        yield* step("asking", { returns: Schema.Json, retry: { times: 20, schedule: Schedule.spaced("200 millis") } }, Effect.gen(function* () {
          const open = yield* runs({ keyPrefix: "c/", status: "waiting" });
          if (open.length < 2) return yield* Effect.fail(new Error("not yet"));
          return open.length;
        }));
        return yield* step("end", { returns: Schema.Json }, Effect.gen(function* () {
          const taken = yield* withdraw({ run: found.one, name: "ok", reason: "not needed" });
          const no = yield* withdraw({ run: found.one, name: "nothing" });
          yield* cancel(found.two, "not needed either");
          const listed = yield* runs({ workflow: "child", keyPrefix: "c/", limit: 5 });
          return { taken, no, again: found.again === found.two, listed: listed.map((each) => [each.key, each.title]) };
        }));
      }
      if (what === "myself") {
        yield* step("myself", { returns: Schema.Void }, cancel(run.id, "no"));
      }
    }),
  ),
];
`;

export default {
  title: "workflow steps that signal, keep values and run other workflows",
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
    const statusOf = (runId) =>
      t.database("SELECT status FROM workflow_runs WHERE run_id = ?", runId)[0]?.status;
    const reaches = (runId, status) => until(() => statusOf(runId) === status, `${status} of ${runId}`);
    const get = (label, runId) => t.call(label, "workflows.get", { runId });
    const waiting = (workflow) =>
      until(
        () =>
          t.database(
            "SELECT r.run_id FROM workflow_runs r JOIN workflow_waits w ON w.run_id = r.run_id WHERE r.workflow = ? AND w.signalled_at IS NULL",
            workflow,
          )[0]?.run_id,
        `a run of ${workflow} that waits`,
      );

    await t.call("switch on", "server.updateSettings", { patch: { workflowsEnabled: true } });
    const source = parts(join(t.project, "parts.log"));
    await t.call("save", "workflows.saveDefinition", { name: "parts.ts", source });
    const token = await until(
      () => t.database("SELECT token FROM workflow_hooks WHERE hook_id = 'wf-parts.go'")[0]?.token,
      "the hook",
    );
    const start = async (what) => {
      const answer = await t.http(`start ${what}`, {
        method: "POST",
        path: `/api/hooks/wf-parts.go/${token}?k-${what}`,
        body: what,
        headers: { "content-type": "text/plain" },
        auth: false,
      });
      return answer.body?.runId;
    };

    const invoking = await start("invoke");
    const asked = await waiting("child");
    await reaches(invoking, "waiting");
    await t.restart();
    await t.connect();
    await reaches(asked, "waiting");
    await get("invoking, after a restart", invoking);
    await t.call("answer the invoked", "workflows.answer", { runId: asked, name: "ok", choice: "yes" });
    await reaches(invoking, "completed");
    await get("invoked", invoking);

    const signals = await start("signals");
    await reaches(signals, "completed");
    await get("signals", signals);
    const listener = await until(
      () => t.database("SELECT run_id FROM workflow_runs WHERE workflow = 'listener'")[0]?.run_id,
      "the listener",
    );
    await reaches(listener, "completed");
    await get("the listener", listener);

    for (const [what, status] of [
      ["store", "completed"],
      ["misfit", "paused"],
      ["others", "completed"],
      ["myself", "paused"],
    ]) {
      const run = await start(what);
      await reaches(run, status);
      await get(what, run);
    }
  },
};
