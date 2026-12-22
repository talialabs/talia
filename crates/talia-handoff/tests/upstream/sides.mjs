// Two servers for a move: a repository each, linked through a proxy that writes
// down what goes between them, and the ways to watch both threads.
import { mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { killEverything } from "../../../../parity/lib/run/server.mjs";
import { MODEL, recorder, start } from "../../../talia-peers/tests/upstream/servers.mjs";
import { connect, namer } from "./lib.mjs";

export { MODEL };

export const steps = [];

/** The two sides, a project on each, and `left` linked to `right` with `access`. */
export async function sides(source, destination, { access = "full-access", settings = {} } = {}) {
  const dir = mkdtempSync(path.join(tmpdir(), "talia-handoff-"));
  const opened = [];
  const close = async () => {
    for (const side of opened) await side.down?.().catch(() => {});
    for (const proxy of proxies) await proxy.close().catch(() => {});
    killEverything();
    rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
  };
  const proxies = [];
  try {
    const a = await start(source, dir, "left", settings);
    opened.push(a);
    const b = await start(destination, dir, "right", settings);
    opened.push(b);
    connect(a);
    connect(b);
    b.projectId = "right-project-main";
    await b.call("projects.mutate", {
      type: "project.create",
      commandId: "right-command-project",
      projectId: b.projectId,
      title: "Project",
      workspaceRoot: b.sandbox.project,
    });
    const proxy = await recorder(b.port);
    proxies.push(proxy);
    const { body } = await b.post("/api/auth/pairing-token", { access, purpose: "peer-link" });
    const link = await a.call("peerLinks.link", { url: proxy.origin, access, pairingCode: body.credential });
    if (link.failed || link.clientError) throw new Error(`link: ${JSON.stringify(link)}`);
    const known = [
      [dir, "<dir>"],
      [a.descriptor.environmentId, "<left environment>"],
      [b.descriptor.environmentId, "<right environment>"],
    ];
    const name = namer(known);
    const step = (title, value) => {
      steps.push({ step: title, answer: name(value === undefined ? null : JSON.parse(JSON.stringify(value))) });
      return value;
    };
    return { dir, a, b, proxy, environmentId: b.descriptor.environmentId, step, close };
  } catch (error) {
    await close();
    throw error;
  }
}

/** The last of each record a thread stream told, by its id. */
export function folded(items) {
  const thread = { thread: undefined, messages: new Map(), runs: new Map(), turnItems: new Map() };
  for (const { event, projection } of items) {
    if (projection) {
      thread.thread = projection.thread;
      for (const key of ["messages", "runs", "turnItems"]) {
        for (const record of projection[key] ?? []) thread[key].set(record.id, record);
      }
    }
    if (!event) continue;
    if (event.type === "message.updated") thread.messages.set(event.payload.id, event.payload);
    if (event.type === "run.updated" || event.type === "run.created") thread.runs.set(event.payload.id, event.payload);
    if (event.type === "turn-item.updated") thread.turnItems.set(event.payload.id, event.payload);
    if (event.type.startsWith("thread.") && event.payload?.lineage) thread.thread = event.payload;
  }
  return { thread: thread.thread, messages: [...thread.messages.values()], runs: [...thread.runs.values()], turnItems: [...thread.turnItems.values()] };
}

export const ENDED = /^(completed|failed|cancelled|interrupted|rolled_back)$/;

/** A thread of `side` as it is now. */
export async function read(side, threadId) {
  const stream = await side.client.subscribe("orchestration.subscribeThread", { threadId, afterSequence: 0 });
  await stream.waitFor((items) => items.length > 0);
  const { items } = await stream.close({ quietMs: 300 });
  return folded(items);
}

/** Watches a thread from now on: what it tells, and until when. */
export async function watch(side, threadId) {
  const stream = await side.client.subscribe("orchestration.subscribeThread", { threadId, afterSequence: 0 });
  await stream.waitFor((items) => items.length > 0);
  const before = stream.items.length;
  return {
    stream,
    now: () => folded(stream.items),
    events: () => stream.items.slice(before).flatMap(({ event }) => (event ? [event] : [])),
    until: async (what, holds, timeoutMs = 60_000) => {
      await stream.waitFor(() => holds(folded(stream.items)), timeoutMs);
      if (!holds(folded(stream.items))) {
        throw new Error(`did not happen: ${what}\n${JSON.stringify(folded(stream.items).thread?.handoff)}`);
      }
      return folded(stream.items);
    },
    close: () => stream.close({ quietMs: 300 }),
  };
}

/** Every turn of the thread is over, the one of `messageId` too. */
export const settled = (messageId) => (thread) =>
  thread.runs.some((run) => run.userMessageId === messageId) && thread.runs.every((run) => ENDED.test(run.status));

/** What the scripted agent of `side` was told, newest session last. */
export function prompts(side) {
  const root = path.join(side.sandbox.home, ".claude", "projects");
  const found = [];
  let folders;
  try {
    folders = readdirSync(root);
  } catch {
    return found;
  }
  for (const folder of folders.sort()) {
    for (const file of readdirSync(path.join(root, folder)).sort()) {
      if (!file.endsWith(".jsonl")) continue;
      for (const line of readFileSync(path.join(root, folder, file), "utf8").split("\n").filter(Boolean)) {
        const { type, message, timestamp } = JSON.parse(line);
        // A tool's result is a "user" line too; only what was said to the agent is wanted.
        if (type === "user" && typeof message?.content === "string") found.push({ timestamp, content: message.content });
      }
    }
  }
  return found.sort((x, y) => x.timestamp.localeCompare(y.timestamp)).map(({ content }) => content);
}

/** What a thread is, without what differs by itself. */
export function shape({ thread, messages, runs, turnItems }) {
  const {
    createdAt, updatedAt, lastVisitedAt, activeProviderThreadId, pullRequests,
    linkedPullRequest, branchPullRequest, ...rest
  } = thread;
  return {
    thread: rest,
    messages: messages.map(({ id, role, text, createdBy, creationSource, linkedSender, runId, notification }) => ({
      id, role, text, createdBy, creationSource, linkedSender, runId: runId === null ? null : "<run>", notification,
    })),
    runs: runs.map(({ status, userMessageId }) => ({ status, userMessageId })),
    turnItems: turnItems
      .sort((x, y) => x.ordinal - y.ordinal)
      // A request to move is compared whole: it is this crate's own item.
      .map((item) => {
        const { type, status, ordinal, title } = item;
        if (type !== "handoff_request") return { type, status, ordinal, title };
        const { startedAt, completedAt, updatedAt, threadId, runId, nodeId, providerThreadId, providerTurnId, ...rest } = item;
        return rest;
      }),
  };
}

/** The moves of a source thread, as its events tell them. */
export function handoffEvents(events) {
  return events
    .filter((event) => event.type === "thread.metadata-updated" || (event.type === "turn-item.updated" && event.payload.type === "handoff_request"))
    .map((event) => ({
      type: event.type,
      ...(event.type === "turn-item.updated"
        ? { handoffStatus: event.payload.handoffStatus, status: event.payload.status, failure: event.payload.failure }
        : { handoff: event.payload.handoff, linkOrigin: event.payload.linkOrigin }),
    }));
}
