// Workflows without a run: the Labs switch, definition files read, saved,
// refused and deleted, and the lists the page shows.
const workflow = (name, extra = "", body = "") => `const { workflow } = T3;

export default workflow(
  "${name}",
  { version: 1, payload: Schema.Struct({ name: Schema.String })${extra} },
  Effect.fn(function* () {${body}}),
);
`;

export default {
  title: "workflow definitions and lists",
  priority: 2,
  covers: [
    "rpc:workflows.subscribe",
    "rpc:workflows.counts",
    "rpc:workflows.get",
    "rpc:workflows.about",
    "rpc:workflows.resume",
    "rpc:workflows.getDefinition",
    "rpc:workflows.saveDefinition",
    "rpc:workflows.deleteDefinition",
    "setting:workflowsEnabled",
  ],
  async run(t) {
    await t.connect();
    const read = (label) => t.call(label, "workflows.getDefinition", {});
    const save = (label, name, source) => t.call(label, "workflows.saveDefinition", { name, source });
    const remove = (label, name) => t.call(label, "workflows.deleteDefinition", { name });
    const switchTo = (label, on) =>
      t.call(label, "server.updateSettings", { patch: { workflowsEnabled: on } });

    await read("definitions while off");
    await save("save while off", "release.ts", workflow("release"));
    await t.call("run while off", "workflows.get", { runId: "nope" });
    await t.call("about while off", "workflows.about", { subject: "https://example.com/1" });
    const lists = await t.subscribe("lists", "workflows.subscribe", { changes: true });
    const counts = await t.subscribe("counts", "workflows.counts", {});
    await lists.waitFor((item) => item.definition === undefined, "the list while off");

    await switchTo("switch on", true);
    await lists.waitFor((item) => item.definition !== undefined, "the first list while on");
    await read("an empty folder");
    await t.call("run with nothing defined", "workflows.get", { runId: "nope" });
    await t.call("resume with nothing defined", "workflows.resume", { runId: "nope" });
    await t.call("about with nothing defined", "workflows.about", {
      subject: "https://example.com/1",
    });

    const names = (item) => (item.workflows ?? []).map((w) => w.name).join();
    await save("save", "release.ts", workflow("release", ', asks: { ship: "Ship it?" }'));
    await lists.waitFor((item) => names(item) === "release", "the saved workflow");
    await read("one file");
    await save("a second file", "Audit.ts", workflow("audit", ", concurrency: 2"));
    await lists.waitFor((item) => names(item) === "audit,release", "both workflows");

    await save("a syntax error", "broken.js", "T3.workflow(\n  const = 1;\n");
    await save("an unknown option", "option.ts", workflow("option", ", retries: 1"));
    await save("no payload", "payload.ts", 'T3.workflow("p", { version: 1 }, () => {});\n');
    await save("a throwing file", "throws.ts", 'throw new Error("not today");\n');
    await save("an export that is none", "export.ts", "export default 5;\n");
    await save("a name defined twice", "copy.ts", workflow("release"));
    await save("a path", "../outside.ts", workflow("outside"));
    await save("another extension", "release.json", "{}");
    await save("two of one name", "twice.ts", `${workflow("twice")}T3.workflow("twice", { version: 1, payload: Schema.Struct({}) }, () => {});\n`);
    await t.call("run not found", "workflows.get", { runId: "nope" });

    await remove("delete what is not there", "nope.ts");
    await remove("delete", "release.ts");
    await lists.waitFor((item) => names(item) === "audit", "one workflow left");
    await read("after the delete");

    await switchTo("switch off", false);
    await read("definitions after switching off");
    await lists.waitFor(
      (item, index) => item.definition === undefined && item.workflows?.length === 0,
      "the list after switching off",
    );
    await t.settle();
    await lists.close();
    await counts.close();
  },
};
