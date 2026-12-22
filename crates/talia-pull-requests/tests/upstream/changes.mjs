// How upstream tells that the threads linked to pull requests or issues
// changed (`makeLinkedThreadsChangeDetector`): a run of events, each with what
// it answered. Everything is invented.

import { file, pkg, writeExpected } from "./lib.mjs";

const DateTime = await pkg("effect/DateTime");
const { makeLinkedThreadsChangeDetector } = await file("apps/server/src/pullRequest/linkedThreads.ts");

const time = (second) => `2026-01-02T03:04:${String(second).padStart(2, "0")}.000Z`;
const link = (number, more = {}) => ({ host: "github.com", repository: "Acme/App", number, source: "agent", ...more });
const issue = (key, more = {}) => ({ tracker: "linear", host: "linear.app", scope: "Acme", key, ...more });

const thread = (second, more = {}) => ({
  title: "Thread",
  projectId: "app",
  lineage: {},
  deletedAt: null,
  archivedAt: null,
  settledAt: null,
  settledOverride: null,
  pullRequests: [],
  updatedAt: time(second),
  ...more,
});

const events = [];
const on = (type, threadId, second, payload = {}) =>
  events.push({ type, threadId, occurredAt: time(second), payload });
const changed = (threadId, second, more) => on("thread.metadata-updated", threadId, second, thread(second, more));

on("run.updated", "one", 1);
on("thread.created", "one", 2, thread(2));
on("run.updated", "one", 3);
changed("two", 3);
changed("one", 4, { pullRequests: [link(1)] });
on("message.updated", "one", 3);
on("message.updated", "one", 6);
on("message.updated", "one", 6);
changed("one", 7, { pullRequests: [link(1)] });
changed("one", 7, { pullRequests: [link(1)] });
changed("one", 8, { pullRequests: [link(1, { repository: "acme/APP" })] });
changed("one", 9, { pullRequests: [link(1), link(2)] });
changed("one", 10, { pullRequests: [link(2), link(1)] });
changed("one", 11, { pullRequests: [link(1), link(2)], title: "Renamed" });
changed("one", 12, { pullRequests: [link(1), link(2)], title: "Renamed", archivedAt: time(12) });
changed("one", 13, { pullRequests: [link(1), link(2)], title: "Renamed", settledOverride: "settled" });
changed("one", 14, { pullRequests: [link(1), link(2)], title: "Renamed", settledAt: time(14) });
on("thread.pull-request-link-updated", "one", 15, { number: 1 });
changed("one", 16, { pullRequests: [link(1, { source: "stack-dismissed" })] });
on("message.updated", "one", 17);
changed("one", 18, { issues: [issue("AB-1")] });
changed("one", 19, { issues: [issue(" ab-1 ", { scope: "acme" })] });
changed("one", 20, { issues: [issue("AB-2")] });
changed("one", 21, { issues: [issue("AB-2")], lineage: { sideChat: true } });
changed("one", 22, { issues: [issue("AB-2")] });
on("thread.deleted", "one", 23, thread(23, { issues: [issue("AB-2")], deletedAt: time(23) }));
on("message.updated", "one", 24);
on("thread.deleted", "three", 25, thread(25, { deletedAt: time(25) }));

const detect = makeLinkedThreadsChangeDetector();
const utc = (text) => DateTime.makeUnsafe(text);
writeExpected(
  "changes",
  events.map((event) => {
    const payload = "updatedAt" in event.payload ? { ...event.payload, updatedAt: utc(event.payload.updatedAt) } : event.payload;
    const change = detect({ ...event, occurredAt: utc(event.occurredAt), payload });
    return { event, change };
  }),
);
