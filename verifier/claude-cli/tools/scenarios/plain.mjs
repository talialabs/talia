// A plain text turn in a fresh session, with the control requests upstream sends
// around every turn: rename_session after the open, get_context_usage after the
// result, and mcp_status.
import { run, isInit } from "../lib.mjs";

await run("plain", async ({ open }) => {
  const session = open();
  await session.call("initializationResult");
  await session.request({ subtype: "rename_session", title: "wire capture", source: "host" });
  await session.turn("Reply with the word ok and nothing else.");
  await session.call("getContextUsage", { detail: "summary" });
  await session.call("mcpServerStatus");
  await session.waitFor(isInit, { label: "init" });
  await session.close();
});
