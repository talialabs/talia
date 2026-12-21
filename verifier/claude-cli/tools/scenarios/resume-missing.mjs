// Resuming a session id that has no transcript. No request reaches the API.
import { randomUUID } from "node:crypto";
import { run, sleep } from "../lib.mjs";

await run("resume-missing", async ({ open }) => {
  const session = open({ resume: randomUUID() });
  session.offer("Reply with the word ok and nothing else.");
  await session.waitFor(() => false, { timeoutMs: 30_000, label: "stream end" }).catch(() => {});
  await sleep(500);
  await session.close();
});
