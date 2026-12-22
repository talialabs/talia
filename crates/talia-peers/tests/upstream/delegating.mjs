// An agent of the linking side hands work to the linked one: a task and its
// result, a question that comes back, a follow-up, a task called off, one that
// ends after the linking side was away, and a launch that says when it is over.
//   delegating.mjs <linking side> <linked side> [output file]    (upstream | talia)
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { killEverything } from "../../../../parity/lib/run/server.mjs";
import { agentOf, names, step, steps } from "./agent.mjs";
import { MODEL, linkTo, start } from "./servers.mjs";

const [linking, linked, output] = process.argv.slice(2);
const dir = mkdtempSync(path.join(tmpdir(), "talia-delegating-"));
const sides = [];
try {
  const a = await start(linking, dir, "left");
  sides.push(a);
  const b = await start(linked, dir, "right");
  sides.push(b);
  names.set(a.descriptor.environmentId, "<left>");
  names.set(b.descriptor.environmentId, "<right>");
  const environmentId = b.descriptor.environmentId;
  await b.launch("hello");
  await linkTo(a, b, "full-access");
  const projectId = b.projectId;

  const agent = await agentOf(a);
  const { tool, woken } = agent;

  step("the links an agent sees", await tool("t3_environment_links", {}));
  const { projects } = await tool("t3_project_list", { environmentId });
  step("the projects there", projects.map(({ id, title }) => ({ id, title })));

  const delegate = (task, more = {}) => tool("delegate_task", { task, title: "A task there", target: { environmentId, projectId }, ...more });
  const first = step("a task is handed over", await delegate("say hello"));
  await woken("its result comes back", /Delegated task[\s\S]*Hello from the parity CLI/);
  step("its status", await tool("task_status", { taskId: first.taskId }));
  const child = first.remoteChild?.threadId ?? (await tool("task_status", { taskId: first.taskId })).remoteChild.threadId;
  const { projection } = await b.client.subscribe("orchestration.subscribeThread", { threadId: child }).then(async (stream) => {
    await stream.waitFor((items) => items.length > 0);
    return (await stream.close()).items[0];
  });
  const { title, runtimeMode, interactionMode, lineage, createdBy, creationSource, linkOrigin } = projection.thread;
  step("the thread there", { title, runtimeMode, interactionMode, lineage, createdBy, creationSource, linkOrigin: linkOrigin && { ...linkOrigin, sessionId: "<session>" } });
  step("a follow-up", await tool("t3_thread_send", { environmentId, threadId: child, message: "PARITY RECALL The password is plum" }));
  await woken("and its result", /I recall plum/);

  const asking = step("a task that asks", await delegate("PARITY ASK"));
  await woken("its question comes back", /is blocked on a question/);
  const there = asking.remoteChild?.threadId ?? (await tool("task_status", { taskId: asking.taskId })).remoteChild.threadId;
  const { requestIds } = step("what is asked there", await tool("t3_pending_request", { action: "list", environmentId, threadId: there }));
  const [requestId] = requestIds;
  const { questions } = step("the question", await tool("t3_pending_request", { action: "read", environmentId, threadId: there, requestId }));
  step("the answer", await tool("t3_pending_request", { action: "respond", environmentId, threadId: there, requestId, answers: { [questions[0].id]: "Blue" } }));
  await woken("the result after it", /The colour is Blue/);

  const held = step("a task that goes on", await delegate("PARITY HOLD"));
  step("it is called off", await tool("task_cancel", { taskId: held.taskId, reason: "Not needed" }));
  step("its status then", await tool("task_status", { taskId: held.taskId }));

  const away = step("a task that waits", await delegate("PARITY WAIT and say hello"));
  await agent.pause();
  await a.down();
  writeFileSync(`${b.sandbox.claudeLog}.go`, "");
  await a.up();
  await agent.follow();
  await agent.until("a result after a restart", () => agent.told().filter((text) => /Delegated task[\s\S]*Hello from the parity CLI/.test(text)).length >= 2);
  step("its status after the linking side was away", await tool("task_status", { taskId: away.taskId }));

  const launched = step("a launch", await tool("t3_thread_launch", { environmentId, projectId, title: "Launched", modelSelection: MODEL, message: "hello", notifyOnCompletion: true }));
  if (launched.threadId) await woken("its end is told", /The thread you launched/);
  step("a task for an environment that is not linked", await tool("delegate_task", { task: "x", target: { environmentId: "nobody", projectId } }));
} catch (error) {
  console.error(JSON.stringify(steps, null, 1));
  for (const { name, sandbox } of sides) {
    const lines = readFileSync(sandbox.serverLog, "utf8").split("\n").filter((line) => /WARN|ERROR/.test(line));
    console.error(`${name}: ${lines.slice(-5).join("\n")}`);
  }
  throw error;
} finally {
  for (const side of sides) await side.down().catch(() => {});
  killEverything();
  rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
}
const text = `${JSON.stringify(steps, null, 1)}\n`;
if (output) writeFileSync(output, text);
else process.stdout.write(text);
process.exit(0);
