// Interrupts: one while a tool runs, one while text streams. Then a normal turn
// in the same process, to show the session carries on.
import { run, toolUseIn } from "../lib.mjs";

await run("interrupt", async ({ open }) => {
  const session = open();
  let from = session.count();
  // The CLI refuses a bare `sleep`, so the long command is a loop.
  session.offer(
    "Run the shell command `for i in $(seq 1 30); do echo tick $i; sleep 1; done` with the Bash tool, in the foreground. Then reply with the word done.",
  );
  await session.waitFor(
    (message) => message.type === "system" && message.subtype === "task_started",
    { from, label: "task_started" },
  );
  await session.call("interrupt");
  await session.waitFor((message) => message.type === "result", { from, label: "result" });

  from = session.count();
  session.offer("Count from 1 to 400, one number per line, with no other text.");
  await session.waitFor(
    (message) =>
      message.type === "stream_event" &&
      message.event.type === "content_block_delta" &&
      message.event.delta.type === "text_delta",
    { from, label: "first text delta" },
  );
  await session.call("interrupt");
  await session.waitFor((message) => message.type === "result", { from, label: "result" });

  await session.turn("Reply with the word ok and nothing else.");
  void toolUseIn;
  await session.close();
});
