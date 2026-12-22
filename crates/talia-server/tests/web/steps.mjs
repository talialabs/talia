// What a person does in the web app, step by step.
import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";

/** What the guard of the real `claude` lets through (`real-claude.mjs`). */
export const REAL = { model: "claude-haiku-5-5", commands: ["echo talia-42", "sleep 60"] };

const HELLO = "This is the second paragraph.";

/** What is in the conversation; the last one, as the message before may say the same. */
const said = (page, text) => page.getByRole("region", { name: "Conversation" }).getByText(text).last();

const composer = (page) => page.getByRole("textbox", { name: /^Message/ });

async function send(page, text) {
  await composer(page).click();
  await composer(page).pressSequentially(text);
  await page.getByRole("button", { name: "Submit message" }).click();
}

/** The rows of the timeline as text, without times of day. */
async function conversation(page) {
  const rows = await page.locator("[data-timeline-row-id]").allInnerTexts();
  const lines = rows.flatMap((row) => row.split("\n")).map((line) => line.trim());
  return lines.filter((line) => line && !/^\d+:\d\d [AP]M$/.test(line));
}

async function signIn({ page, origin, token, settle, shoot }) {
  await page.goto(`${origin}/pair#token=${token}`);
  await page.getByRole("button", { name: "Start", exact: true }).waitFor();
  await settle();
  await shoot("signed-in");
  await page.getByRole("button", { name: "Start", exact: true }).click();
}

/** Adds the sandbox's project, which opens a new thread in it. */
async function addProject({ page, sandbox, settle, shoot }) {
  await page.getByRole("button", { name: "Add project" }).last().click();
  await page.getByRole("option", { name: /^Local folder/ }).click();
  const search = page.getByRole("dialog").getByRole("combobox");
  await search.fill(sandbox.project);
  await settle(1_500);
  await search.press("Enter");
  await page.waitForURL(/\/draft\//);
  await settle();
  await shoot("new-thread");
}

async function pickModel({ page, shoot }) {
  await page.getByRole("button", { name: /Opus/ }).last().click();
  await shoot("models");
  const haiku = page.getByRole("option", { name: /Haiku 5\.5/ }).first();
  await haiku.click();
  // The menu stays open for the options of the model.
  await page.keyboard.press("Escape");
  await haiku.waitFor({ state: "hidden" });
}

const SCRIPTED = {
  tool: { text: "PARITY WRITE a file", answer: "Wrote parity.txt." },
  stopped: { text: "PARITY WRITE a file again, then PARITY HOLD" },
  after: { text: "Are you there?", answer: HELLO },
};
const ASKED = {
  tool: { text: "Run the command `echo talia-42` once, then answer with the single word: first", answer: /^first\W*$/i },
  stopped: { text: "Run the command `sleep 60` once in the foreground, then answer with the single word: slept" },
  after: { text: "Run nothing. What did the first command print? Answer with only that word.", answer: /^talia-42\W*$/ },
};

/** A message that uses a tool, one that is stopped, one after it. */
async function converse(walk) {
  const { page, real, settle, shoot } = walk;
  const { tool, stopped, after } = real ? ASKED : SCRIPTED;
  const slow = { timeout: real ? 90_000 : 30_000 };
  if (real) await pickModel(walk);

  await send(page, tool.text);
  await said(page, tool.answer).waitFor(slow);
  await settle();
  await shoot("tool-call");

  await send(page, stopped.text);
  if (real) await walk.commandRuns(REAL.commands[1]);
  else await said(page, "Holding until interrupted.").waitFor();
  await shoot("before-stop");
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();
  await shoot("stopped");
  if (real) assert.equal(walk.running(REAL.commands[1]), false, "the stopped command is gone");

  await send(page, after.text);
  await said(page, after.answer).waitFor(slow);
  await settle();
  await shoot("answered");
}

/** The server starts again on the same folder and the page is opened again. */
async function restart(walk) {
  const { page, real, settle, shoot, detail } = walk;
  const { after } = real ? ASKED : SCRIPTED;
  const before = await conversation(page);
  assert.ok(before.length >= 6, `the timeline has rows: ${before}`);
  const address = page.url();
  await walk.restart();
  await page.goto(address);
  await said(page, after.answer).waitFor();
  await settle();
  await shoot("after-restart");
  detail(before.map((line) => `  | ${line}`).join("\n"));
  assert.deepEqual(await conversation(page), before, "the conversation after the restart");
}

/** Only an agent that resumed the conversation can answer this. */
async function resume({ page, settle, shoot }) {
  await send(page, "Run nothing. Which command did I stop? Answer with only that command.");
  await said(page, /^`?sleep 60`?\W*$/).waitFor({ timeout: 90_000 });
  await settle();
  await shoot("resumed");
}

/**
 * A thread with more turns than the app loads at first, in a browser that has
 * not seen it: the start of the thread comes when somebody scrolls up to it.
 */
async function longThread(walk) {
  const { page, settle, shoot, calls } = walk;
  const answers = page.getByRole("region", { name: "Conversation" }).getByText(HELLO);
  for (let turn = 1; turn <= 12; turn += 1) {
    await send(page, `Message ${turn} of a long thread`);
    await said(page, `Message ${turn} of a long thread`).waitFor();
    await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
    await answers.last().waitFor();
    await settle(400);
  }
  const fresh = await walk.open(await page.context().cookies());
  const loaded = [];
  fresh.on("response", (response) => {
    const { pathname } = new URL(response.url());
    if (pathname.includes("/threads/")) loaded.push(`${pathname.split("/").at(-1)} ${response.status()}`);
  });
  const from = calls.list.length;
  await fresh.goto(page.url());
  await said(fresh, "Message 12 of a long thread").waitFor();
  await settle();
  await shoot("long-thread", fresh);
  const opened = calls.list.slice(from).filter((call) => call.method === "orchestration.subscribeThread");
  walk.detail(`opened with ${JSON.stringify(opened.map((call) => call.payload.afterSequence ?? "a snapshot"))}; ${loaded}`);
  assert.deepEqual(loaded, [], "the socket alone opens the thread");

  const first = fresh.getByRole("region", { name: "Conversation" }).getByText(SCRIPTED.tool.text, { exact: true });
  await fresh.getByRole("region", { name: "Conversation" }).hover();
  for (let turn = 0; turn < 60 && (await first.count()) === 0; turn += 1) {
    await fresh.mouse.wheel(0, -1_500);
    await delay(200);
  }
  await settle(1_000);
  await shoot("start-of-long-thread", fresh);
  walk.detail(`loaded ${loaded}`);
  assert.equal(await first.count(), 1, "the first message is there after scrolling up");
  assert.ok(loaded.length > 0 && loaded.every((one) => one === "history 200"), `older pages: ${loaded}`);
  await fresh.context().close();
}

/** `needed`: nothing after it can work without it. */
const STEPS = [
  { name: "sign in", run: signIn, needed: true, real: true },
  { name: "add a project", run: addProject, needed: true, real: true },
  { name: "a tool, a stop and an answer", run: converse, needed: true, real: true },
  { name: "the same after a restart", run: restart, real: true },
  { name: "the agent resumes", run: resume, real: "only" },
  { name: "a long thread", run: longThread },
];

export function stepsFor({ real, only }) {
  return STEPS.filter((step) => (real ? step.real : step.real !== "only")).filter(
    (step) => !only || step.needed || step.name.includes(only),
  );
}
