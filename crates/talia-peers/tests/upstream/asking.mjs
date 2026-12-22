// An agent asks its user for a link, in a card. The user answers with a wrong
// code, a right one, one of the links there are, and with no.
//   asking.mjs <linking side> <linked side> [output file]    (upstream | talia)
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { killEverything } from "../../../../parity/lib/run/server.mjs";
import { agentOf, names, step, steps } from "./agent.mjs";
import { start } from "./servers.mjs";

const [linking, linked, output] = process.argv.slice(2);
const dir = mkdtempSync(path.join(tmpdir(), "talia-asking-"));

const sides = [];
try {
  const a = await start(linking, dir, "left");
  sides.push(a);
  const b = await start(linked, dir, "right");
  sides.push(b);
  names.set(a.descriptor.environmentId, "<left>");
  names.set(b.descriptor.environmentId, "<right>");
  const environmentId = b.descriptor.environmentId;
  const agent = await agentOf(a);
  const { threadId } = agent;

  /** The agent asks; the card it made. */
  const ask = async (name, input) => {
    const asked = step(name, await agent.tool("t3_environment_link", input));
    await agent.until(`${name}: a card`, () => agent.cards().some(({ id }) => id === asked.turnItemId));
    return asked.turnItemId;
  };
  const card = async (name, turnItemId, status) => {
    const now = () => agent.cards().find(({ id }) => id === turnItemId);
    await agent.until(name, () => now().linkStatus === status);
    const { type, title, ...rest } = now();
    const fields = ["linkStatus", "url", "hint", "reason", "requestedAccess", "environmentId", "linkedEnvironmentId", "linkedLabel", "linkedAccess", "status"];
    step(name, { type, title, ...Object.fromEntries(fields.map((field) => [field, rest[field]])) });
  };
  const answer = (turnItemId, given) => a.call("peerLinks.answerRequest", { threadId, turnItemId, answer: given });

  const first = await ask("a card is asked for", { hint: "vps", reason: "To run the tests there.", requestedAccess: "auto" });
  await card("the card", first, "pending");
  const link = { type: "link", urls: [b.origin], access: "full-access" };
  step("a wrong code", await answer(first, { ...link, pairingCode: "ABCDEFGH2345" }));
  await card("which ends the card", first, "failed");
  await agent.woken("and the agent hears of it", /^Linking a machine failed/);
  const again = await ask("so it is asked for again", { hint: "vps" });
  const { body } = await b.post("/api/auth/pairing-token", { access: "full-access", purpose: "peer-link" });
  step("a right code", await answer(again, { ...link, pairingCode: body.credential }));
  await card("the card once linked", again, "linked");
  await agent.woken("the agent hears of it", /^The user linked/);
  step("the answer twice", await answer(again, { type: "decline" }));
  step("the links then", await agent.tool("t3_environment_links", {}));
  step("a machine that is linked", await agent.tool("t3_environment_link", { environmentId }));

  const second = await ask("another card", { hint: "the box" });
  step("one there is", await answer(second, { type: "use-existing", environmentId }));
  await card("the card then", second, "linked");
  const third = await ask("a third card", { url: "http://127.0.0.1:9" });
  step("a machine that is not linked", await answer(third, { type: "use-existing", environmentId: "nobody" }));
  await card("the card after that", third, "failed");
  const last = await ask("a fourth card", {});
  step("a no", await answer(last, { type: "decline" }));
  await card("the card after a no", last, "declined");
  step("a card that is none", await answer("nothing", { type: "decline" }));
  await agent.until("five answers are heard", () => agent.told().filter((text) => !/PARITY|^hello$/.test(text)).length >= 5);
  step("all the agent heard", agent.told().filter((text) => !/PARITY|^hello$/.test(text)));

  step("the tool that forgets", await agent.tool("t3_environment_unlink", { environmentId }));
  step("and again", await agent.tool("t3_environment_unlink", { environmentId }));
} catch (error) {
  console.error(JSON.stringify(steps, null, 1));
  for (const { name, sandbox } of sides) {
    const lines = readFileSync(sandbox.serverLog, "utf8").split("\n").filter((line) => /WARN|ERROR/.test(line));
    console.error(`${name}: ${lines.slice(-5).join("\n")}`);
  }
  throw error;
} finally {
  for (const side of sides) await side.down().catch(() => {});
  killEverything();
  rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
}
const text = `${JSON.stringify(steps, null, 1)}\n`;
if (output) writeFileSync(output, text);
else process.stdout.write(text);
process.exit(0);
