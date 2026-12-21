// A model change, a flag-settings change and a permission-mode change between
// turns of one process, as upstream applies a changed selection to a live query.
import { run, OTHER_MODEL } from "../lib.mjs";

await run("model-and-mode", async ({ open }) => {
  const session = open();
  await session.turn("Reply with the word one and nothing else.");
  await session.call("setModel", OTHER_MODEL);
  await session.call("applyFlagSettings", { effortLevel: "low", fastMode: null, ultracode: null });
  await session.call("setPermissionMode", "acceptEdits");
  await session.turn("Reply with the word two and nothing else.");
  await session.call("setPermissionMode", "plan");
  await session.call("setPermissionMode", "bypassPermissions");
  await session.close();
});
