// A title, a branch name and a commit message written by OpenCode 2, each in a
// session of its own that is refused what it asks to do and is removed again,
// and what OpenCode was asked for them.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createProject, threadPayload, turnEnds } from "./shared/flows.mjs";

const model = { instanceId: "opencode", model: "anthropic/claude-parity" };

/** The requests about the sessions of texts, a session at a time. */
function asked(t) {
  const path = join(dirname(t.project), "opencode2.log");
  if (!existsSync(path)) return {};
  const sessions = {};
  const titles = [];
  for (const line of readFileSync(path, "utf8").split("\n").filter(Boolean)) {
    const { pid: _pid, method, path: at, body } = JSON.parse(line);
    if (method === "POST" && at === "/api/session" && body?.title?.startsWith("T3 Code ")) {
      titles.push(body.title);
      const { location: _folder, ...rest } = JSON.parse(JSON.stringify(body, (_, value) => value ?? undefined));
      sessions[body.title] = [{ method, path: at, body: rest }];
      continue;
    }
    const [, id, what = ""] = /^\/api\/session\/ses_text(\d+)(\/.*)?$/.exec(at ?? "") ?? [];
    // The prompt is the server's own text, which other scenarios compare.
    // Which of two texts asked for at once is numbered first is a race.
    if (id) sessions[titles[id - 1]].push({ method, what: what.replace(/ses_text\d+/, "it"), ...(what === "/prompt" ? {} : { body }) });
  }
  return sessions;
}

const removed = (t, count) => Object.values(asked(t)).filter((calls) => calls.some((call) => call.method === "DELETE")).length >= count;

async function until(done) {
  for (let left = 600; left > 0 && !done(); left--) await new Promise((resolve) => setTimeout(resolve, 50));
}

export default {
  title: "texts written by opencode 2",
  priority: 2,
  racing: {
    "thread.metadata-updated": "the title and the branch are written beside the first turn",
  },
  agent: "opencode2",
  settings: {
    textGenerationModelSelection: model,
    providerInstances: { opencode: { driver: "opencode", enabled: true, config: { binaryPath: "opencode2" } } },
  },
  async run(t) {
    await t.connect();
    const projectId = await createProject(t);
    const threadId = t.id("titled");
    // The folder is held until the title is stored: each event carries the whole
    // thread, so which of the two comes first shows in both. The wait has an end
    // of its own, in case no title comes.
    const titled = join(dirname(t.project), "titled");
    const hooks = join(t.project, ".git/hooks");
    mkdirSync(hooks, { recursive: true });
    const held = `#!/bin/sh\nn=0\nwhile [ ! -e '${titled}' ] && [ $n -lt 200 ]; do sleep 0.05; n=$((n + 1)); done\n`;
    writeFileSync(join(hooks, "post-checkout"), held, { mode: 0o755 });
    // The turn is held until the title is there, so that their order is one.
    const text = "PARITY WAIT, say hello";
    await t.call("launch", "orchestration.launchThread", {
      commandId: t.id("launch-titled"),
      creationSource: "web",
      threadId,
      projectId,
      title: text,
      generateTitle: true,
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      // A temporary branch is given a name generated for it. Given here, so that
      // the worktree's folder is named alike on both sides.
      workspaceStrategy: { type: "worktree", baseRef: "main", branch: "t3/0123abcd" },
      initialMessage: { messageId: t.id("message-titled"), text, attachments: [] },
    });
    const stored = () =>
      t.database("SELECT 1 FROM orchestration_events WHERE command_id = ?", `${t.id("launch-titled")}:title-complete`).length > 0;
    await until(stored);
    if (!stored()) throw new Error("the title was never stored");
    writeFileSync(titled, "");
    await until(() => removed(t, 2));
    // Watched without being recorded: how many events the preparation of a
    // worktree writes before and after the texts arrive is a race.
    const follow = () =>
      t.subscribe("follow", "orchestration.subscribeThread", threadPayload(threadId), { recorded: false });
    const thread = await follow();
    await thread.waitFor((item) => JSON.stringify(item).includes("A title by OpenCode 2"), "the title");
    await until(() => existsSync(join(t.project, ".git/refs/heads/t3/a-branch-by-opencode")));
    await t.settle();
    t.releaseClaude();
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await thread.close();
    const last = await follow();
    const first = await last.waitFor((item) => item.kind === "snapshot", "the thread");
    await last.close();

    writeFileSync(join(t.project, "note.txt"), "a note\n");
    const action = await t.subscribe("commit", "git.runStackedAction", {
      actionId: t.id("commit"),
      cwd: t.project,
      action: "commit",
    }, { recorded: false });
    await action.waitFor((item) => item.kind === "action_finished" || item.kind === "action_failed", "the commit");
    await action.close();
    await until(() => removed(t, 3));
    await t.settle();
    const { title, branch } = first.projection.thread;
    const commit = execFileSync("git", ["log", "-1", "--format=%B"], { cwd: t.project, encoding: "utf8" });
    t.record("what opencode 2 wrote", { title, branch, commit });
    // The title and the branch name are asked for at the same time.
    t.record("how opencode 2 is asked for texts", Object.fromEntries(Object.entries(asked(t)).sort()));
  },
};
