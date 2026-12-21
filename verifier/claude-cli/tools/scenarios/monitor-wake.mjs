// A Monitor: a background watcher whose output lines wake the session while it
// is idle. The recordings exercise this as claude_background_monitor_wake.
import { run, sleep } from "../lib.mjs";

await run("monitor-wake", async ({ open }) => {
  const session = open();
  const first = await session.turn(
    "Use the Monitor tool to run the command `sleep 4; echo first-event; sleep 4; echo second-event` with description `two events`. Then reply with the word watching and end your turn. Each time you are later told about an event, reply with only the word seen.",
  );
  // Wake turns: results that no prompt of ours asked for. Wait for two, or give up quietly.
  let from = first.index + 1;
  for (let wake = 0; wake < 2; wake++) {
    const next = await session
      .waitFor((message) => message.type === "result", { from, label: "wake result", timeoutMs: 45_000 })
      .catch(() => null);
    if (next === null || next.message === null) break;
    from = next.index + 1;
  }
  await sleep(3000);
  await session.close();
});
