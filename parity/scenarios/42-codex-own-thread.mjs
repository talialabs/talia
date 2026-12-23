// A conversation that was held in Codex itself goes on here.
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createProject, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

const NATIVE = "01900000-0000-7000-8000-000000000042";

export default {
  title: "a thread of codex itself goes on",
  priority: 2,
  codex: true,
  // Upstream against itself has both orders: what the session says once the
  // thread is resumed lands before the run starts, or after it.
  racing: {
    "provider-session.updated":
      "the session manager stores what the resume reports while the run's start stores its own events",
  },
  async run(t) {
    const home = join(dirname(t.project), "home/.codex");
    mkdirSync(home, { recursive: true });
    const turn = { id: "own-turn", status: "completed", prompt: "The password is PLUM", answers: [], startedAt: 1_790_000_000, completedAt: 1_790_000_001 };
    const thread = { id: NATIVE, cwd: t.project, createdAt: 1_790_000_000, turns: [turn] };
    writeFileSync(join(home, "parity-threads.json"), JSON.stringify({ [NATIVE]: thread }));

    await t.connect();
    const projectId = await createProject(t);
    const threadId = t.id("own");
    await t.dispatch("create it", {
      type: "thread.create",
      commandId: t.id("create-own"),
      createdBy: "user",
      creationSource: "web",
      threadId,
      projectId,
      title: "From Codex",
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      importedNativeThread: { ref: { driver: "codex", nativeId: NATIVE, strength: "strong" } },
    });
    const stream = await watchThread(t, threadId, "the thread");
    await sendMessage(t, threadId, "recall", "PARITY RECALL");
    await turnEnds(stream, "completed", 1);
    await t.settle();
    await stream.close();
  },
};
