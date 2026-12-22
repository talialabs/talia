// An agent of a server that calls the server's tools as it is told to
// (`PARITY CALL` of the scripted one), and the steps it is watched in.
export const steps = [];
export const names = new Map();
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
export const step = (name, value) => {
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

/** A thread of `a` whose agent calls tools. */
export async function agentOf(a) {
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
  /** The cards of the thread with a link to make, newest state last. */
  const cards = () => {
    const found = new Map();
    for (const { event, projection } of watch.items) {
      const changed = event?.type === "turn-item.updated" ? [event.payload] : (projection?.turnItems ?? []);
      for (const item of changed) if (item.type === "link_request") found.set(item.id, item);
    }
    return [...found.values()];
  };
  /** What a tool gave the parent's agent. */
  const tool = async (name, input) => {
    // Its turn about the last thing it heard is over first.
    await until("an answer to all it was told", () => {
      const runs = new Map();
      for (const { event, projection } of watch.items) {
        for (const run of event?.type === "run.updated" ? [event.payload] : (projection?.runs ?? [])) runs.set(run.id, run);
      }
      const heard = new Set([...runs.values()].map(({ userMessageId }) => userMessageId));
      const ended = [...runs.values()].every(({ status }) => /completed|failed|cancelled|interrupted/.test(status));
      return ended && said(watch.items).every(({ role, id }) => role !== "user" || heard.has(id));
    });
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
  return { threadId: parent, follow, pause: () => watch.close(), told, cards, until, tool, woken };
}
