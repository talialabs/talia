// What a worktree offers is read again once its setup script has written into it.
import { existsSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createProject, threadPayload, turnEnds } from "./shared/flows.mjs";

export default {
  title: "a setup script's skills are found",
  priority: 2,
  async run(t) {
    await t.connect();
    // The script writes only when told to, so the folder has been read before.
    const go = join(t.project, ".git", "write-the-skill");
    const skill = "---\\nname: made\\ndescription: Made by the setup script\\n---\\n";
    const command = [
      `while [ ! -e "${go}" ]; do sleep 0.1; done`,
      "mkdir -p .claude/skills/made",
      `printf -- '${skill}' > .claude/skills/made/SKILL.md`,
    ].join("; ");
    const projectId = await createProject(t, "project", {
      // The agent waits for the script, so that nothing else stores events beside it.
      scripts: [{ id: "setup", name: "Setup", command, icon: "configure", runOnWorktreeCreate: true, async: false }],
    });
    const threadId = t.id("thread");
    await t.call("launch thread", "orchestration.launchThread", {
      commandId: t.id("launch"),
      creationSource: "web",
      threadId,
      projectId,
      title: "Say hello",
      modelSelection: t.model,
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "worktree", baseRef: "main", branch: "parity/skills" },
      initialMessage: { messageId: t.id("message-1"), text: "PARITY hello", attachments: [] },
    }, { recorded: false });
    const thread = await t.subscribe("watch", "orchestration.subscribeThread", threadPayload(threadId), {
      recorded: false,
    });
    const placed = await thread.waitFor((item) => /"worktreePath":"/.test(JSON.stringify(item)), "the worktree");
    const cwd = JSON.parse(`"${JSON.stringify(placed).match(/"worktreePath":"((?:[^"\\]|\\.)*)"/)[1]}"`);
    for (let waited = 0; !existsSync(join(cwd, "README.md")) && waited < 100; waited++) await t.settle(100);

    // What the instance says of the worktree.
    const offered = async () => {
      const answer = await t.call(
        "the folder",
        "server.refreshProviders",
        { instanceId: "claudeAgent", cwd, workspaceSnapshotsOnDemand: true },
        { recorded: false },
      );
      const claude = answer.value?.providers?.find((it) => it.instanceId === "claudeAgent");
      const folder = claude?.workspaceSnapshots?.find((it) => it.cwd === cwd);
      return folder && { skills: folder.skills.map((it) => it.name), rescanned: "workspaceRescannedAt" in claude };
    };
    t.record("before the script has written", await offered());
    writeFileSync(go, "");
    let after = await offered();
    for (let waited = 0; !after?.skills.includes("made") && waited < 100; waited++) {
      await t.settle(200);
      after = await offered();
    }
    t.record("after it", after);
    // The agent's turn comes after the script; nothing may still run at the end.
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await thread.close();
  },
};
