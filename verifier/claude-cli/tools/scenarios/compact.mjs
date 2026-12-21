// A manual compaction: one turn, then the prompt "/compact", which is how
// upstream's compactThread asks for it.
import { run } from "../lib.mjs";

await run("compact", async ({ open }) => {
  const session = open();
  await session.turn("Reply with the word ok and nothing else.");
  await session.turn("/compact");
  await session.turn("Reply with the word after and nothing else.");
  await session.close();
});
