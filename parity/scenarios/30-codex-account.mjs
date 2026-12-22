// A second Codex account: a home with its own login that shares everything else.
// A thread of the first account goes on with the second, and with the first
// again.
//
// Two orders vary from run to run: whether the end of the resume
// (`provider-session.updated`) is stored before or after the start of the run
// (upstream against itself differs there too), and which of the two sessions
// ends first when the server stops (so far only seen between upstream and
// talia, within a millisecond). When nothing but the order of events and
// `stream_version` differs there, run it again.
import { lstatSync, mkdirSync, readFileSync, readdirSync, readlinkSync, symlinkSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createThread, openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const shape = (folder) =>
  Object.fromEntries(
    readdirSync(folder)
      .sort()
      .map((name) => {
        const path = join(folder, name);
        const stat = lstatSync(path);
        if (stat.isSymbolicLink()) return [name, { link: readlinkSync(path) }];
        if (stat.isDirectory()) return [name, "folder"];
        // The scripted codex keeps its threads here, with times.
        return [name, name === "parity-threads.json" ? "threads" : readFileSync(path, "utf8")];
      }),
  );

export default {
  title: "a codex account with a home of its own",
  priority: 1,
  codex: true,
  async run(t) {
    const home = join(dirname(t.project), "home");
    const [shared, own] = [join(home, ".codex"), join(home, ".codex-work")];
    for (const folder of [shared, own, join(own, "log")]) mkdirSync(folder, { recursive: true });
    for (const [path, text] of [
      [join(shared, "config.toml"), 'model = "gpt-parity"\n'],
      [join(shared, "auth.json"), "the first login"],
      [join(shared, "models_cache.json"), "{}"],
      [join(shared, "state_5.sqlite"), ""],
      // As after Codex has run once. Without it only talia makes the link.
      [join(shared, ".sqlite-maintenance.lock"), ""],
      [join(own, "auth.json"), "the second login"],
    ]) {
      writeFileSync(path, text);
    }
    symlinkSync(join(shared, "models_cache.json"), join(own, "models_cache.json"));

    await t.connect();
    await t.call("add the account", "server.updateSettings", {
      patch: {
        providerInstances: {
          codex_work: { driver: "codex", enabled: true, config: { shadowHomePath: "~/.codex-work" } },
        },
      },
    });
    await t.settle(3000);
    const { projectId, threadId, thread } = await openThread(t);
    await sendMessage(t, threadId, "first", "PARITY hello from the first");
    await turnEnds(thread, "completed", 1);
    await t.settle();

    const second = { ...t.model, instanceId: "codex_work" };
    await sendMessage(t, threadId, "second", "PARITY hello from the second", { modelSelection: second });
    await turnEnds(thread, "completed", 2);
    await t.settle();
    await sendMessage(t, threadId, "back", "PARITY hello from the first again", { modelSelection: t.model });
    await turnEnds(thread, "completed", 3);
    await t.settle();
    await thread.close();

    const other = await createThread(t, projectId, { name: "other" });
    const watched = await watchThread(t, other, "the other thread");
    await sendMessage(t, other, "alone", "PARITY RUN a command", { modelSelection: second });
    await turnEnds(watched, "completed", 1);
    await t.settle();
    await watched.close();
    t.record("the shared home", shape(shared));
    t.record("the account's home", shape(own));
  },
};
