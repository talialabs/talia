// A question to the user. The AskUserQuestion tool arrives through the
// permission callback even in bypassPermissions mode; the answer goes back as
// the tool's updated input, as upstream sends it.
import { run } from "../lib.mjs";

await run("ask-user", async ({ open }) => {
  const session = open({
    permission: (toolName, input, options) => {
      if (toolName !== "AskUserQuestion") {
        return { behavior: "allow", updatedInput: input, toolUseID: options.toolUseID };
      }
      const answers = Object.fromEntries(
        input.questions.map((question) => [question.question, question.options[0].label]),
      );
      return {
        behavior: "allow",
        updatedInput: { questions: input.questions, answers },
        toolUseID: options.toolUseID,
      };
    },
  });
  await session.turn(
    "Use the AskUserQuestion tool to ask me one question, `Tea or coffee?`, with header `Drink` and the two options `Tea` and `Coffee`. Then reply with only my answer.",
  );
  await session.close();
});
