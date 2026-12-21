// Tool calls that need approval, in permission mode "default": one allowed, one
// denied the way upstream denies a declined request, one denied with
// `interrupt` (upstream's answer to a cancelled request), and one allowed for
// the session with the permission updates the CLI suggested. The last comes
// last because it changes the session's permission mode.
import { run } from "../lib.mjs";

await run("permission", async ({ open }) => {
  let decision = "accept";
  const session = open({
    permissionMode: "default",
    permission: (_toolName, input, options) => {
      if (decision === "accept") {
        return {
          behavior: "allow",
          updatedInput: input,
          toolUseID: options.toolUseID,
          decisionClassification: "user_temporary",
        };
      }
      if (decision === "acceptForSession") {
        return {
          behavior: "allow",
          updatedInput: input,
          updatedPermissions: (options.suggestions ?? []).map((suggestion) => ({
            ...suggestion,
            destination: "session",
          })),
          toolUseID: options.toolUseID,
          decisionClassification: "user_permanent",
        };
      }
      return {
        behavior: "deny",
        message: "User declined tool execution.",
        toolUseID: options.toolUseID,
        decisionClassification: "user_reject",
        ...(decision === "cancel" ? { interrupt: true } : {}),
      };
    },
  });
  const write = (name) =>
    `Use the Write tool to create the file ${name} containing the word ok. If it is refused, do not try anything else. Then reply with the word done.`;
  await session.turn(write("a.txt"));
  decision = "decline";
  await session.turn(write("b.txt"));
  decision = "cancel";
  await session.turn(write("c.txt"));
  decision = "acceptForSession";
  await session.turn(write("d.txt"));
  await session.request({ subtype: "list_permission_rules" });
  await session.close();
});
