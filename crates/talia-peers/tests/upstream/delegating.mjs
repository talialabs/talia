// An agent of the linking side hands work to the linked one: a task and its
// result, a question that comes back, a follow-up, a task called off, one that
// ends after the linking side was away, and a launch that says when it is over.
//   delegating.mjs <linking side> <linked side> [output file]    (upstream | talia)
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { killEverything } from "../../../../parity/lib/run/server.mjs";
import { MODEL, linkTo, start } from "./servers.mjs";

const [linking, linked, output] = process.argv.slice(2);
const dir = mkdtempSync(path.join(tmpdir(), "talia-delegating-"));
const steps = [];
const names = new Map();
/** Numbers the ids in the order they are first told. */
const nameOf = (id, kind) => {
  if (!names.has(id)) names.set(id, `<${kind} ${[...names.values()].filter((name) => name.startsWith(`<${kind} `)).length + 1}>`);
  return names.get(id);
};
const UUID = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}";
const normal = (text) =>
  text
    .replaceAll(/127\.0\.0\.1:\d+/g, "<address>")
    .replaceAll(/\d{4}-\d\d-\d\dT[\d:.]+Z/g, "<time>")
    .replaceAll(/\b(?:node|run|runtime-request|mcp|message|thread|command):[\w:%.-]*\d[\w:%.-]*/g, (id) => nameOf(id, "id"))
    .replaceAll(new RegExp(UUID, "g"), (id) => nameOf(id, "id"))
    .replaceAll(/\(…[0-9a-f]{4}\)/g, "(…<end>)")
    .replaceAll(/(?:left|right)-(?:thread|project|message|command)-\d+/g, (id) => nameOf(id, "id"));
const step = (name, value) => {
  // How far the thread there has got by then, and how much happened before it.
  if (value?.workState === "working") value = { ...value, status: "<under way>" };
  if (value?.sequence) value = { ...value, sequence: "<sequence>" };
  steps.push({ step: name, answer: JSON.parse(normal(JSON.stringify(value ?? null))) });
  return value;
};
const parsed = (text) => {
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
};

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

  const parent = await a.launch("hello");
  let watch;
  /** The messages and the ends of the parent's turns, as they come. */
  const follow = async () => {
    watch = await a.client.subscribe("orchestration.subscribeThread", { threadId: parent, afterSequence: 0 });
  };
  await follow();
  /** What was said in a thread, from its snapshot and what came after. */
  const said = (items) => {
    const found = new Map();
    for (const { event, projection } of items) {
      const changed = event?.type === "message.updated" ? [event.payload] : (projection?.messages ?? []);
      for (const message of changed) found.set(message.id, message);
    }
    return [...found.values()];
  };
  const told = () => said(watch.items).filter(({ role }) => role === "user").map(({ text }) => text ?? "");
  const until = async (what, holds) => {
    await watch.waitFor(() => holds(), 60_000);
    if (!holds()) throw new Error(`did not happen: ${what}\n${JSON.stringify(said(watch.items).map(({ text }) => text), null, 1)}`);
  };
  /** What a tool gave the parent's agent. */
  const tool = async (name, input) => {
    // A word meant for the agent there must not reach this one's script.
    await a.say(parent, `PARITY CALL ${name} ${JSON.stringify(input).replaceAll("PARITY", "\\u0050ARITY")}`);
    const stream = await a.client.subscribe("orchestration.subscribeThread", { threadId: parent, afterSequence: 0 });
    await stream.waitFor((items) => items.length > 0);
    const { items } = await stream.close({ quietMs: 300 });
    const asked = said(items).findLastIndex(({ role, text }) => role === "user" && text?.startsWith(`PARITY CALL ${name} `));
    return parsed(said(items).slice(asked).find(({ role }) => role === "assistant")?.text);
  };
  /** The message that woke the parent, and what it said to it. */
  const woken = async (name, words) => {
    await until(name, () => told().some((text) => words.test(text)));
    const text = told().findLast((it) => words.test(it));
    step(name, text);
    return text;
  };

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
  await watch.close();
  await a.down();
  writeFileSync(`${b.sandbox.claudeLog}.go`, "");
  await a.up();
  await follow();
  await until("a result after a restart", () => told().filter((text) => /Delegated task[\s\S]*Hello from the parity CLI/.test(text)).length >= 2);
  step("its status after the linking side was away", await tool("task_status", { taskId: away.taskId }));

  const launched = step("a launch", await tool("t3_thread_launch", { environmentId, projectId, title: "Launched", modelSelection: MODEL, message: "hello", notifyOnCompletion: true }));
  if (launched.threadId) await woken("its end is told", /The thread you launched/);
  step("a task for an environment that is not linked", await tool("delegate_task", { task: "x", target: { environmentId: "nobody", projectId } }));
} catch (error) {
  console.error(JSON.stringify(steps, null, 1));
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
