// A background shell command that finishes after the turn has ended and wakes
// the session: the CLI starts a turn by itself, with no prompt from the client.
import { run, sleep } from "../lib.mjs";

await run("background-wake", async ({ open }) => {
  const session = open();
  const first = await session.turn(
    "Run the shell command `for i in $(seq 1 8); do echo tick $i; sleep 1; done; echo finished` with the Bash tool and run_in_background set to true. Then reply with the word started and end your turn. When you are later told the command completed, reply with the word woke.",
  );
  // The wake turn: a result that no prompt of ours asked for.
  await session.waitFor((message) => message.type === "result", {
    from: first.index + 1,
    label: "wake result",
    timeoutMs: 90_000,
  });
  await sleep(2000);
  await session.close();
});
