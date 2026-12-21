// Plan mode. The ExitPlanMode tool arrives through the permission callback;
// upstream captures the plan and denies the call with a fixed message.
import { run } from "../lib.mjs";

await run("plan", async ({ open }) => {
  const session = open({
    permissionMode: "plan",
    permission: (toolName, input, options) =>
      toolName === "ExitPlanMode"
        ? {
            behavior: "deny",
            message:
              "The client captured your proposed plan. Stop here and wait for the user's feedback or implementation request in a later turn.",
            toolUseID: options.toolUseID,
          }
        : { behavior: "allow", updatedInput: input, toolUseID: options.toolUseID },
  });
  await session.turn(
    "Plan how to create a file named x.txt containing the word ok. Do not explore; the plan is one step. Present it with the ExitPlanMode tool.",
  );
  await session.close();
});
