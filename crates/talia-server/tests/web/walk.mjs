// What a person does in the web app, step by step.
import assert from "node:assert/strict";

export async function signIn({ page, origin, token, settle, shoot }) {
  await page.goto(`${origin}/pair#token=${token}`);
  await page.getByRole("button", { name: "Start", exact: true }).waitFor();
  await settle();
  await shoot("01-signed-in");
  await page.getByRole("button", { name: "Start", exact: true }).click();
}

/** Adds the sandbox's project, which opens a new thread in it. */
export async function addProject({ page, sandbox, settle, shoot }) {
  await page.getByRole("button", { name: "Add project" }).last().click();
  await page.getByRole("option", { name: /^Local folder/ }).click();
  const search = page.getByRole("dialog").getByRole("combobox");
  await search.fill(sandbox.project);
  await settle(1_500);
  await search.press("Enter");
  await page.waitForURL(/\/draft\//);
  await settle();
  await shoot("02-new-thread");
}

/** The rows of the timeline as text, without times of day. */
async function conversation(page) {
  const rows = await page.locator("[data-timeline-row-id]").allInnerTexts();
  const lines = rows.flatMap((row) => row.split("\n")).map((line) => line.trim());
  return lines.filter((line) => line && !/^\d+:\d\d [AP]M$/.test(line));
}

/** What the app only tells screen readers, such as "Done" after a run. */
const announced = async (page) =>
  (await page.locator("[role=status]").allInnerTexts()).map((text) => text.trim()).filter(Boolean).join(", ");

/** What the guard of the real `claude` lets through (`real-claude.mjs`). */
export const REAL = { model: "claude-haiku-5-5", commands: ["echo talia-42", "sleep 60"] };

const SCRIPTED = [
  { text: "PARITY WRITE a file", answer: "Wrote parity.txt." },
  { text: "PARITY WRITE a file again, then PARITY HOLD", stopAt: "Holding until interrupted." },
  { text: "Are you there?", answer: "This is the second paragraph." },
];
const ASKED = [
  { text: "Run the command `echo talia-42` once, then answer with the single word: first", answer: /^first\W*$/i },
  // Stopped while the command runs.
  { text: "Run the command `sleep 60` once in the foreground, then answer with the single word: slept" },
  {
    text: "Run nothing. What did the first command print? Answer with only that word.",
    answer: /^talia-42\W*$/,
  },
];

async function pickModel({ page, shoot }) {
  await page.getByRole("button", { name: /Opus/ }).last().click();
  await shoot("02b-models");
  await page.getByRole("option", { name: /Haiku 5\.5/ }).first().click();
  // The menu stays open for the options of the model.
  await page.keyboard.press("Escape");
  await page.getByRole("option", { name: /Haiku 5\.5/ }).first().waitFor({ state: "hidden" });
}

/**
 * Three messages: one that uses a tool, one that is stopped, one after it. Then
 * the server starts again on the same folder and the page is opened again. The
 * real `claude` gets one more message then, which it can only answer if it
 * resumes the conversation.
 */
export async function converse(walk, { restart, real }) {
  const { page, settle, shoot } = walk;
  const [tool, stopped, last] = real ? ASKED : SCRIPTED;
  // What the agent says, not the message that asked for it.
  const said = (text) => page.getByRole("region", { name: "Conversation" }).getByText(text).last();
  const send = async (text) => {
    const composer = page.getByRole("textbox", { name: /^Message/ });
    await composer.click();
    await composer.pressSequentially(text);
    await page.getByRole("button", { name: "Submit message" }).click();
  };
  const slow = { timeout: real ? 90_000 : 30_000 };

  if (real) await pickModel(walk);
  await send(tool.text);
  await said(tool.answer).waitFor(slow);
  await settle();
  await shoot("03-tool-call");

  await send(stopped.text);
  if (real) await walk.commandRuns(REAL.commands[1]);
  else await said(stopped.stopAt).waitFor();
  await shoot("04-before-stop");
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said("Run interrupted").waitFor();
  await settle();
  await shoot("05-stopped");
  if (real) assert.equal(walk.running(REAL.commands[1]), false, "the stopped command is gone");

  await send(last.text);
  await said(last.answer).waitFor(slow);
  await settle();
  await shoot("06-answered");

  const before = await conversation(page);
  assert.ok(before.length >= 6, `the timeline has rows: ${before}`);
  console.log(`  announced: ${await announced(page)}`);
  const address = page.url();
  await restart();
  await page.goto(address);
  await said(last.answer).waitFor();
  await settle();
  await shoot("07-after-restart");
  console.log(`  announced: ${await announced(page)}`);
  assert.deepEqual(await conversation(page), before, "the conversation after the restart");
  console.log(`\n${before.map((line) => `  | ${line}`).join("\n")}`);
  console.log("\nthe conversation is the same after the restart, and the browser is still signed in");

  if (!real) return;
  await send("Run nothing. Which command did I stop? Answer with only that command.");
  await said(/^`?sleep 60`?\W*$/).waitFor(slow);
  await settle();
  await shoot("08-resumed");
  console.log("the agent still knows the conversation after the restart");
}
