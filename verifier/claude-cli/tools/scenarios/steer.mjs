// Steering: a second prompt offered with priority "next" while a turn is running
// a foreground tool. Also a third prompt offered with no priority while the
// turn is still running, which the CLI queues as the next turn.
import { run } from "../lib.mjs";

await run("steer", async ({ open }) => {
  const session = open();
  const from = session.count();
  session.offer(
    "Run the shell command `for i in $(seq 1 6); do echo tick $i; sleep 1; done` with the Bash tool, in the foreground. Then reply with the word first.",
  );
  await session.waitFor(
    (message) => message.type === "system" && message.subtype === "task_started",
    { from, label: "task_started" },
  );
  session.offer("When the command has finished, also say the word second.", { priority: "next" });
  const first = await session.waitFor((message) => message.type === "result", { from, label: "result" });

  // A queued prompt: offered while the next turn is running, without a priority.
  const next = first.index + 1;
  session.offer("Count from 1 to 60, one number per line, with no other text.");
  await session.waitFor((message) => message.type === "stream_event", { from: next, label: "stream" });
  session.offer("Reply with the word queued and nothing else.");
  const second = await session.waitFor((message) => message.type === "result", { from: next, label: "result" });
  await session.waitFor((message) => message.type === "result", { from: second.index + 1, label: "result" });
  await session.close();
});
