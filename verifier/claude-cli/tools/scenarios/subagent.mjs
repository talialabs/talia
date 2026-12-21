// Two subagents started with the Agent tool, one in the foreground and one in
// the background. A SubagentStart hook is registered as upstream registers it
// when the thread has device tools.
import { run } from "../lib.mjs";

await run("subagent", async ({ open }) => {
  const session = open({
    subagentStartHook: async () => ({
      hookSpecificOutput: {
        hookEventName: "SubagentStart",
        additionalContext: "This subagent is part of a protocol capture.",
      },
    }),
  });
  const agent = (background, task) =>
    `Use the Agent tool once, with subagent_type general-purpose, description \`say ok\`, prompt \`${task}\` and run_in_background set to ${background}. Then reply with the word done.`;
  // A foreground subagent: the Agent tool call returns the subagent's answer.
  await session.turn(
    agent(false, "Run the shell command 'echo hi' with the Bash tool. Then reply with the word ok and nothing else."),
  );
  // A background subagent: the turn ends first, and the subagent's completion
  // wakes the session for a turn of its own.
  const launched = await session.turn(agent(true, "Reply with the word ok and nothing else."));
  await session.waitFor((message) => message.type === "result", {
    from: launched.index + 1,
    label: "wake result",
    timeoutMs: 90_000,
  });
  await session.close();
});
