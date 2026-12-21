// Hook events on the stream. Upstream's recordings (made with CLI 2.1.111) have
// system/hook_started and system/hook_response frames for a SessionStart hook.
// This registers a SessionStart command hook through the flag settings (no
// settings file is touched) and runs one turn twice: first with upstream's
// options, then with the SDK's includeHookEvents option, which upstream does
// not set.
import { run } from "../lib.mjs";

await run("session-hook", async ({ open }) => {
  const settings = {
    showThinkingSummaries: true,
    hooks: { SessionStart: [{ hooks: [{ type: "command", command: "true" }] }] },
  };
  const first = open({ overrides: { settings } });
  await first.turn("Reply with the word ok and nothing else.");
  await first.close();
  const second = open({ overrides: { settings, includeHookEvents: true } });
  await second.turn("Reply with the word ok and nothing else.");
  await second.close();
});
