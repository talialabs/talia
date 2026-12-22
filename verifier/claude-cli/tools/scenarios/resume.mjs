// A session resumed in new processes: a plain resume, a resume cut back to an
// earlier message (resumeSessionAt, which is how upstream rolls back), and a
// fork made with the SDK's forkSession and then resumed under its new id.
import { run, sdk } from "../lib.mjs";

await run("resume", async ({ open, cwd, log }) => {
  const first = open();
  const one = await first.turn("Remember the word pineapple. Reply with the word ok and nothing else.");
  const sessionId = one.message.session_id;
  await first.turn("Remember the word walnut too. Reply with the word ok and nothing else.");
  await first.close();

  const history = await sdk.getSessionMessages(sessionId, { dir: cwd });
  log({
    kind: "note",
    text: "getSessionMessages",
    rows: history.map((row) => ({ type: row.type, uuid: row.uuid })),
  });
  const firstAssistant = history.find((row) => row.type === "assistant");

  const second = open({ resume: sessionId });
  await second.turn("Which words did I ask you to remember? Reply with only the words.");
  await second.close();

  const third = open({ resume: sessionId, resumeSessionAt: firstAssistant.uuid });
  await third.turn("Which words did I ask you to remember? Reply with only the words.");
  await third.close();

  log({ kind: "call", name: "session.fork", args: [{ sessionId, upToMessageId: firstAssistant.uuid }] });
  const forked = await sdk.forkSession(sessionId, { upToMessageId: firstAssistant.uuid, dir: cwd });
  log({ kind: "return", name: "session.fork", value: forked });
  const forkedHistory = await sdk.getSessionMessages(forked.sessionId, { dir: cwd });
  log({
    kind: "note",
    text: "getSessionMessages (fork)",
    rows: forkedHistory.map((row) => ({ type: row.type, uuid: row.uuid })),
  });
  const fourth = open({ resume: forked.sessionId });
  await fourth.turn("Which words did I ask you to remember? Reply with only the words.");
  await fourth.close();
});
