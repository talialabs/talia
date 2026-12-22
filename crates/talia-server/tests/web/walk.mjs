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

/**
 * Three messages: one that uses a tool, one that is stopped, one after it. Then
 * the server starts again on the same folder and the page is opened again.
 */
export async function converse({ page, settle, shoot }, { restart }) {
  const seen = (text) => page.getByRole("region", { name: "Conversation" }).getByText(text).last();
  const send = async (text) => {
    const composer = page.getByRole("textbox", { name: /^Message/ });
    await composer.click();
    await composer.pressSequentially(text);
    await page.getByRole("button", { name: "Submit message" }).click();
  };

  await send("PARITY WRITE a file");
  await seen("Wrote parity.txt.").waitFor();
  await settle();
  await shoot("03-tool-call");

  await send("PARITY WRITE a file again, then PARITY HOLD");
  await seen("Holding until interrupted.").waitFor();
  await shoot("04-before-stop");
  await page.getByRole("button", { name: "Stop generation" }).click();
  await seen("Run interrupted").waitFor();
  await settle();
  await shoot("05-stopped");

  await send("Are you there?");
  await seen("This is the second paragraph.").waitFor();
  await settle();
  await shoot("06-answered");

  const before = await conversation(page);
  assert.ok(before.length >= 6, `the timeline has rows: ${before}`);
  console.log(`  announced: ${await announced(page)}`);
  const address = page.url();
  await restart();
  await page.goto(address);
  await seen("This is the second paragraph.").waitFor();
  await settle();
  await shoot("07-after-restart");
  console.log(`  announced: ${await announced(page)}`);
  assert.deepEqual(await conversation(page), before, "the conversation after the restart");
  console.log(`\n${before.map((line) => `  | ${line}`).join("\n")}`);
  console.log("\nthe conversation is the same after the restart, and the browser is still signed in");
}
