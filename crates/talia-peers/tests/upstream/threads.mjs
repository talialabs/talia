// A thread of the linked side read from the linking one: what the relay gives
// is what the owner gives its own client, now and while the thread goes on.
//   threads.mjs <linking side> <linked side> [output file]    (upstream | talia)
import { rmSync, writeFileSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";

import { killEverything } from "../../../../parity/lib/run/server.mjs";
import { MODEL, linkTo, start } from "./servers.mjs";

const [linking, linked, output] = process.argv.slice(2);
const dir = mkdtempSync(path.join(tmpdir(), "talia-threads-"));
const steps = [];
const step = (name, answer) => {
  // What a library of upstream's says of a failure is not talia's to repeat.
  const plain = (key, value) => (key === "cause" && typeof value === "object" && !Array.isArray(value) ? undefined : value);
  steps.push({ step: name, answer: JSON.parse(JSON.stringify(answer ?? null, plain)?.replaceAll(/127\.0\.0\.1:\d+/g, "<address>")) });
  return answer;
};
/** `true`, or where the two part. */
const same = (relayed, owned, at = "") => {
  if (isDeepStrictEqual(relayed, owned)) return true;
  if (relayed && owned && typeof relayed === "object" && typeof owned === "object") {
    for (const key of new Set([...Object.keys(owned), ...Object.keys(relayed)])) {
      const found = same(relayed[key], owned[key], `${at}.${key}`);
      if (found !== true) return found;
    }
  }
  return { at, relayed: relayed ?? null, owned: owned ?? null };
};
const ended = (count) => (items) =>
  items.filter(({ kind, event }) => kind === "event" && event.type === "run.updated" && event.payload.status === "completed").length >= count;

const sides = [];
try {
  const a = await start(linking, dir, "left");
  sides.push(a);
  const b = await start(linked, dir, "right", {}, { PARITY_BEAT_MS: "30" });
  sides.push(b);
  await linkTo(a, b, "read-only");
  const environmentId = b.descriptor.environmentId;
  step("the right one shares its threads", b.descriptor.capabilities.linkThreadStream);

  const threadId = await b.launch("PARITY WRITE a file");
  for (let turn = 2; turn <= 12; turn += 1) await b.say(threadId, `turn ${turn}`);

  const accepts = { acceptCompactTurnItems: true, acceptDedupedBodies: true, acceptTextDeltas: true, acceptCompactItemBodies: true };
  const own = await b.client.subscribe("orchestration.subscribeThread", { threadId, acceptBoundedSnapshot: true, ...accepts });
  const here = await a.client.subscribe("peerLinks.subscribeThread", { environmentId, threadId, ifSnapshotMatches: null, ...accepts });
  await own.waitFor((items) => items.length > 0);
  await here.waitFor((items) => items.length > 0);
  const { snapshotHash, ...relayed } = here.items[0];
  step("the snapshot is the owner's", same(relayed, own.items[0]));
  step("with a hash", /^[0-9a-f]{64}$/.test(snapshotHash));
  step("no table of ids is left in it", [relayed.ids ?? null, relayed.idTable ?? null]);

  await b.say(threadId, "one more");
  await own.waitFor(ended(1));
  await here.waitFor(ended(1));
  const states = ({ items }) => items.filter(({ event }) => event?.type === "run.updated").map(({ sequence, event }) => [sequence, event.payload.status]);
  const [ours, theirs] = [await here.close(), await own.close()];
  step("a turn arrives as it goes", same(states(ours).at(-1), states(theirs).at(-1)));

  // Read again: nothing changed since the first of these two.
  const reading = async (ifSnapshotMatches) => {
    const stream = await a.client.subscribe("peerLinks.subscribeThread", {
      environmentId, threadId, ...(ifSnapshotMatches === undefined ? {} : { ifSnapshotMatches }), ...accepts,
    });
    await stream.waitFor((items) => items.length > 0);
    return (await stream.close()).items[0];
  };
  const first = await reading(null);
  const unchanged = await reading(first.snapshotHash);
  step("the hash of what the client has", unchanged.kind === "snapshot" ? same(unchanged, first) : unchanged);
  step("the hash of something else", (await reading("0".repeat(64))).kind);
  step("an old client gets no hash", "snapshotHash" in (await reading(undefined)));
  step("the hash stays", (await reading(null)).snapshotHash === first.snapshotHash);

  const cursor = first.historyCursor;
  step("there is more before it", typeof cursor);
  const page = await a.call("peerLinks.threadHistoryPage", { environmentId, threadId, cursor });
  const answer = await fetch(`${b.origin}/api/orchestration/threads/${threadId}/history?${new URLSearchParams({ cursor })}`, {
    headers: { cookie: b.cookie, "x-t3-orchestration-protocol": "2" },
  });
  step("the page before it is the owner's", same(page, await answer.json()));
  step("a cursor that is none", await a.call("peerLinks.threadHistoryPage", { environmentId, threadId, cursor: "x" }));
  const itemId = page.items.map(({ item }) => item).find(({ type }) => type === "file_change")?.id ?? page.items[0].item.id;
  const item = await a.call("peerLinks.threadItem", { environmentId, threadId, itemId });
  step("an item is the owner's", same(item, await b.call("orchestration.getTurnItem", { threadId, itemId })));
  step("an item that is none", await a.call("peerLinks.threadItem", { environmentId, threadId, itemId: "nothing" }));

  step("a thread that is none", await a.call("peerLinks.threadItem", { environmentId, threadId: "nothing", itemId }));
  step("an environment that is not linked", await a.call("peerLinks.threadItem", { environmentId: "nobody", threadId, itemId }));
  const [listed] = (await a.call("peerLinks.list", {})).links;
  step("the link is well after that", listed.lastError);

  const open = await a.client.subscribe("peerLinks.subscribeThread", { environmentId, threadId, ifSnapshotMatches: null });
  await open.waitFor((items) => items.length > 0);
  await b.down();
  await open.waitFor(() => false, 5_000);
  step("a stream whose owner stops", (await open.close()).exit ?? "still open");
  step("an item while the owner is down", await a.call("peerLinks.threadItem", { environmentId, threadId, itemId }));
  await b.up();
  await b.post("/api/auth/clients/revoke-others", {});
  step("an item after the owner ended the link", await a.call("peerLinks.threadItem", { environmentId, threadId, itemId }));
  step("which the list says", (await a.call("peerLinks.list", {})).links[0].lastError);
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
