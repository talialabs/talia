// What the proofs do on a home with upstream's own server and the scripted
// `claude`: first a calm one, in which everything has ended, then one that is
// in the middle of its work.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import {
  createProject,
  createThread,
  sendMessage,
  SHELL,
  synchronized,
  threadPayload,
  turnEnds,
  watchThread,
} from "../../../parity/scenarios/shared/flows.mjs";

export const SECRET = "import-secret";
const WORK_MODEL = { instanceId: "claudeAgent", model: "claude-sonnet-4-6" };

/** A thread that wrote a file in a worktree of its own; the worktree's path. */
export async function worktreeThread(t, sandbox, projectId, name) {
  const worktree = join(sandbox.base, "worktrees", "project", name);
  execFileSync("git", ["worktree", "add", "-q", "-b", `t3/${name}`, worktree], {
    cwd: sandbox.project,
    env: sandbox.env,
  });
  const threadId = t.id(name);
  await t.dispatch(`create ${name}`, {
    type: "thread.create",
    commandId: t.id(`create-${name}`),
    createdBy: "user",
    creationSource: "web",
    threadId,
    projectId,
    title: `In the worktree ${name}`,
    modelSelection: t.model,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: `t3/${name}`,
    worktreePath: worktree,
  });
  const thread = await watchThread(t, threadId, name);
  await sendMessage(t, threadId, `write-${name}`, "PARITY WRITE a file");
  await turnEnds(thread, "completed", 1);
  await thread.close();
  return worktree;
}

/** Everything here has ended when the server stops. */
export const calm = (sandbox) => ({
  title: "a calm home",
  async run(t) {
    const state = join(sandbox.base, "userdata");
    mkdirSync(join(state, "attachments"), { recursive: true });
    writeFileSync(join(state, "attachments", "note.txt"), "attached");
    await t.connect();
    await t.call("settings", "server.updateSettings", {
      patch: {
        defaultModelSelection: t.model,
        storageCleanup: { worktreeOnMerge: true },
        providerInstances: {
          claude_other: {
            driver: "claudeAgent",
            enabled: true,
            environment: [
              { name: "OTHER_KEY", value: SECRET, sensitive: true },
              { name: "OTHER_NAME", value: "shown", sensitive: false },
            ],
            config: { enabled: true },
          },
        },
        mcpServers: {
          tracker: {
            enabled: false,
            transport: {
              type: "http",
              url: "https://mcp.invalid/mcp",
              headers: [{ name: "Authorization", value: SECRET, sensitive: true }],
            },
          },
        },
      },
    });
    const projectId = await createProject(t);

    const talk = await createThread(t, projectId, { name: "talk" });
    const talking = await watchThread(t, talk, "talk");
    await sendMessage(t, talk, "first", "PARITY WRITE a file please");
    await turnEnds(talking, "completed", 1);
    await sendMessage(t, talk, "second", "PARITY hello");
    await turnEnds(talking, "completed", 2);
    await talking.close();

    await worktreeThread(t, sandbox, projectId, "tree");
    // The checkpoint after the turn.
    await t.settle(1500);
  },
});

/** Starts what a server goes on with, then calls `then` while it does. */
export const busy = (then) => ({
  title: "a busy home",
  async run(t) {
    await t.connect("connect again");
    const projectId = t.id("project");
    await t.call("schedule", "scheduledTasks.upsert", {
      commandId: t.id("schedule"),
      title: "Every hour",
      prompt: "PARITY hello from the schedule",
      enabled: true,
      schedule: { type: "interval", everyMs: 3_600_000 },
      projectId,
      workspaceStrategy: { type: "root" },
      modelSelection: WORK_MODEL,
      runtimeMode: "full-access",
      interactionMode: "default",
    });
    const talk = t.id("talk");
    const talking = await watchThread(t, talk, "talk again");
    await sendMessage(t, talk, "held", "PARITY HOLD the turn");
    await talking.waitFor(
      (item) =>
        item.kind === "event" &&
        item.event.type === "run.updated" &&
        item.event.payload.ordinal === 3 &&
        item.event.payload.status === "running",
      "the held turn",
    );
    await t.dispatch("queue a message", {
      type: "message.dispatch",
      commandId: t.id("send-queued"),
      createdBy: "user",
      creationSource: "web",
      threadId: talk,
      messageId: t.id("message-queued"),
      text: "PARITY hello from the queue",
      attachments: [],
      dispatchMode: { type: "queue_after_active" },
    });

    const asking = await createThread(t, projectId, { name: "asking", runtimeMode: "approval-required" });
    const asked = await watchThread(t, asking, "asking");
    await sendMessage(t, asking, "ask", "PARITY TOOL, may I");
    await asked.waitFor(
      (item) =>
        item.kind === "event" &&
        item.event.type === "turn-item.updated" &&
        item.event.payload.type === "approval_request" &&
        item.event.payload.status === "waiting",
      "the question",
    );
    await t.settle(1000);
    await then(t);
  },
});

/** What the web app asks for: the list, then each thread. */
export const read = (names) => ({
  title: "the threads",
  async run(t) {
    await t.connect();
    const shell = await t.subscribe("shell", "orchestration.subscribeShell", SHELL);
    await shell.waitFor(synchronized, "synchronized");
    await shell.waitFor((item) => item.resolvedRepositoryIdentityRoots, "the projects' repositories");
    await shell.close();
    for (const name of names) {
      const threadId = t.id(name);
      const thread = await t.subscribe(
        `thread ${name}`,
        "orchestration.subscribeThread",
        threadPayload(threadId),
      );
      await thread.waitFor(synchronized, "synchronized");
      await thread.close();
      await t.call(`projection of ${name}`, "orchestration.getThreadProjection", { threadId });
    }
  },
});

/** A message in each thread that came along, and in one with work. */
export const goOn = (names, seen) => ({
  title: "going on",
  async run(t) {
    await t.connect();
    // Time for a server to start what it would start by itself.
    await t.settle(3000);
    seen.before = t.claudeLog();
    for (const name of names) {
      const threadId = t.id(name);
      const thread = await watchThread(t, threadId, name);
      await sendMessage(t, threadId, `after-${name}`, `PARITY hello after ${name}`);
      const end = await thread.waitFor(
        (item) =>
          item.kind === "event" &&
          item.event.type === "run.updated" &&
          item.event.payload.userMessageId === t.id(`message-after-${name}`) &&
          ["completed", "failed", "cancelled", "interrupted"].includes(item.event.payload.status),
        "the end of the turn",
      );
      seen[name] = end.event.payload;
      await thread.close();
    }
    seen.after = t.claudeLog();
  },
});
