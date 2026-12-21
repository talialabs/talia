// The two control requests for background work: background_tasks moves a
// running foreground command to the background, stop_task stops it.
import { run, sleep, toolUseIn } from "../lib.mjs";

await run("background-control", async ({ open }) => {
  const session = open();
  const from = session.count();
  session.offer(
    "Run the shell command `for i in $(seq 1 120); do echo tick $i; sleep 1; done` with the Bash tool, in the foreground. Then reply with the word done.",
  );
  const use = await session.waitFor((message) => toolUseIn(message, "Bash") !== undefined, {
    from,
    label: "Bash tool_use",
  });
  const started = await session.waitFor(
    (message) => message.type === "system" && message.subtype === "task_started",
    { from, label: "task_started" },
  );
  await sleep(1000);
  await session.call("backgroundTasks", toolUseIn(use.message, "Bash").id);
  const first = await session.waitFor((message) => message.type === "result", { from, label: "result" });
  await session.call("stopTask", started.message.task_id);
  // Stopping the task notifies the session, which may answer in a turn of its own.
  await session
    .waitFor((message) => message.type === "result", {
      from: first.index + 1,
      label: "result after stop",
      timeoutMs: 30_000,
    })
    .catch(() => {});
  await session.call("stopTask", "no-such-task");
  await session.close();
});
