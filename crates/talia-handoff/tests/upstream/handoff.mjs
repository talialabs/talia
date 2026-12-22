// Whole moves between two servers, written down on both ends: a thread in the
// project's own folder, one in a worktree, one without a project, one the agent
// asked for, and what is refused.
//   node handoff.mjs <source> <destination> <out.json>
import { chmodSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import path from "node:path";

import { between, checkout, files, gitIn, repository } from "./lib.mjs";
import { MODEL, handoffEvents, prompts, read, settled, shape, sides, steps, watch } from "./sides.mjs";

const [source = "upstream", destination = "upstream", out] = process.argv.slice(2);
const { a, b, proxy, environmentId, step, close } = await sides(source, destination);

let seen = 0;
/** What went between the two since the last look. */
const crossed = (title) => {
  step(title, between(proxy.exchanges.slice(seen)));
  seen = proxy.exchanges.length;
};

const MOVED = /^(departed|failed)$/;

/** Follows a move from `watched` to its end on both sides. */
async function ended(name, watched) {
  const after = await watched.until("the move ends", ({ thread }) => MOVED.test(thread.handoff?.state ?? ""));
  await watched.close();
  step(`${name}: the source's events`, handoffEvents(watched.events()));
  step(`${name}: the source thread`, shape(after));
  crossed(`${name}: between them`);
  const arrived = after.thread.handoff.threadId;
  if (!arrived) return undefined;
  const there = await watch(b, arrived);
  const thread = await there.until("the moved thread goes on", settled(`${arrived}:continue`));
  await there.close();
  step(`${name}: the moved thread`, shape(thread));
  step(`${name}: what its agent was told`, prompts(b).slice(-1));
  return thread;
}

async function move(name, threadId) {
  const watched = await watch(a, threadId);
  step(`${name}: where it can go`, await a.call("threadHandoff.options", { threadId }));
  step(`${name}: move`, await a.call("threadHandoff.start", { threadId, environmentId }));
  return ended(name, watched);
}

let sent = 0;
const dispatch = (side, command) => {
  sent += 1;
  return side.call("orchestration.dispatchCommand", { commandId: `scenario-command-${sent}`, ...command });
};
const send = (side, threadId, text) =>
  dispatch(side, {
    type: "message.dispatch", createdBy: "user", creationSource: "web", threadId, messageId: `scenario-message-${sent + 1}`,
    text, attachments: [], deliveryIntent: "auto", dispatchMode: { type: "start_immediately" },
  });

try {
  const project = a.sandbox.project;
  const write = (root, name, text) => {
    mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    writeFileSync(path.join(root, name), text);
  };

  // A thread in the project's own folder, with history and uncommitted work.
  const root = await a.launch("The password is swordfish.");
  await a.say(root, "PARITY WRITE");
  write(project, "README.md", "# parity\n\nChanged and staged.\n");
  gitIn(a, project, "add", "README.md");
  write(project, "logo.svg", "changed, not staged\n");
  write(project, "notes.txt", "a new file\n");
  step("root: the source checkout", checkout(a, project));
  const moved = await move("root", root);
  const movedTree = moved?.thread.worktreePath ?? b.sandbox.project;
  step("root: the destination checkout", moved && checkout(b, movedTree));
  step("root: the destination repository", repository(b, b.sandbox.project));
  step("root: the source repository", repository(a, project));
  step("root: the source checkout after", checkout(a, project));
  step("departed: a message", await send(a, root, "Are you there?"));
  step("departed: moved again", await a.call("threadHandoff.start", { threadId: root, environmentId }));
  step("departed: where it can go", await a.call("threadHandoff.options", { threadId: root }));

  // A thread with a worktree of its own: commits, and every kind of change.
  const branched = await a.launch("Work on it.", { workspaceStrategy: { type: "worktree", baseRef: "main", branch: "feature/move" } });
  const tree = (await read(a, branched)).thread.worktreePath;
  write(tree, ".gitignore", "ignored.log\nforced.log\n.env\n");
  write(tree, "kept.txt", "kept\n");
  write(tree, "old-name.txt", "a file that will be renamed\n");
  write(tree, "gone.txt", "a file that will be deleted\n");
  write(tree, "sub/deep.txt", "deep\n");
  gitIn(a, tree, "add", "-A");
  gitIn(a, tree, "commit", "--quiet", "-m", "First commit of the branch");
  write(tree, "kept.txt", "kept, then changed and staged\n");
  gitIn(a, tree, "add", "kept.txt");
  gitIn(a, tree, "mv", "old-name.txt", "new-name.txt");
  rmSync(path.join(tree, "gone.txt"));
  write(tree, "sub/deep.txt", "changed, not staged\n");
  write(tree, "untracked.txt", "nobody added this\n");
  write(tree, "run.sh", "#!/bin/sh\necho run\n");
  chmodSync(path.join(tree, "run.sh"), 0o755);
  symlinkSync("kept.txt", path.join(tree, "shortcut"));
  write(tree, "ignored.log", "stays behind\n");
  write(tree, ".env", "STAYS=behind\n");
  write(tree, "forced.log", "ignored, but added by hand\n");
  gitIn(a, tree, "add", "--force", "forced.log");
  step("worktree: the source checkout", checkout(a, tree));
  const arrived = await move("worktree", branched);
  step("worktree: the destination checkout", arrived && checkout(b, arrived.thread.worktreePath));
  step("worktree: the destination repository", repository(b, b.sandbox.project));
  step("worktree: the source repository", repository(a, project));
  step("worktree: the source checkout after", checkout(a, tree));

  // A thread without a project: its folder goes as it is.
  const scratch = await a.call("projects.ensureScratch", {});
  const loose = await a.launch("Note it.", { projectId: scratch.projectId });
  const folder = (await read(a, loose)).thread.worktreePath;
  write(folder, "notes.md", "# Notes\n");
  write(folder, "data/values.txt", "1\n2\n");
  write(folder, "node_modules/left.js", "stays behind\n");
  write(folder, ".env", "STAYS=behind\n");
  const gone = await move("scratch", loose);
  step("scratch: the destination folder", gone && files(gone.thread.worktreePath));
  step("scratch: the source folder after", files(folder));

  // The agent asks for the move; the request is accepted while another turn runs.
  const asked = await a.launch('PARITY CALL t3_thread_handoff {"continuationPrompt":"Carry on over there."}');
  const card = (await read(a, asked)).turnItems.find((item) => item.type === "handoff_request");
  step("asked: the request", shape(await read(a, asked)));
  const watched = await watch(a, asked);
  await send(a, asked, "PARITY HOLD");
  await watched.until("the turn holds", ({ messages }) => messages.some((message) => message.text === "Holding until interrupted."));
  step("asked: accepted mid-turn", await a.call("threadHandoff.start", { threadId: asked, environmentId, turnItemId: card?.id }));
  // The event can reach a watcher after the call that made it has answered.
  await watched.until("the request is accepted", ({ thread }) => thread.handoff?.acceptedAt !== undefined);
  step("asked: while it waits", handoffEvents(watched.events()));
  const run = watched.now().runs.find((found) => found.status === "running");
  await dispatch(a, { type: "run.interrupt", threadId: asked, runId: run?.id });
  await ended("asked", watched);

  // Refusals while a turn runs, and for a place nobody linked.
  const busy = await a.launch("Hold on.");
  const running = await watch(a, busy);
  await send(a, busy, "PARITY HOLD");
  await running.until("the turn holds", ({ messages }) => messages.some((message) => message.text === "Holding until interrupted."));
  step("busy: move", await a.call("threadHandoff.start", { threadId: busy, environmentId }));
  step("busy: where it can go", await a.call("threadHandoff.options", { threadId: busy }));
  step("busy: cancel", await a.call("threadHandoff.cancel", { threadId: busy }));
  step("busy: adopt", await a.call("threadHandoff.adopt", { threadId: busy }));
  step("unknown environment", await a.call("threadHandoff.start", { threadId: busy, environmentId: "nobody" }));
  step("unknown thread", await a.call("threadHandoff.options", { threadId: "nothing" }));
  await running.close();
  crossed("refusals: between them");

  writeFileSync(out, `${JSON.stringify(steps, null, 2)}\n`);
} catch (error) {
  writeFileSync(`${out}.partial`, `${JSON.stringify(steps, null, 2)}\n`);
  throw error;
} finally {
  await close();
}
