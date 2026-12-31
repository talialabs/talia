// What a person does in the web app, step by step.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { connect, createServer } from "node:net";
import { networkInterfaces } from "node:os";
import { basename, dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

import { addAgent, addCodex, addTunnel } from "../../../../parity/lib/run/sandbox.mjs";
import { openAi } from "./openai.mjs";
import { antigravityReleases, codexReleases, replaceClaudeWithItsInstaller } from "./releases.mjs";
import { node, serveGitHub, writeGh, writeNoSsh } from "../../../talia-git-actions/tests/upstream/github.mjs";
import { ISSUES, issues } from "../../../talia-issues/tests/upstream/page-github.mjs";
import { LINEAR, serveLinear } from "../../../talia-issues/tests/upstream/page-linear.mjs";
import { GITLAB, glabRuns, writeGlab } from "../../../talia-issues/tests/upstream/page-gitlab.mjs";
import { FORGEJO, gtRuns, writeGt } from "../../../talia-issues/tests/upstream/page-forgejo.mjs";
import { GITCAFE, serveHosted, TANSTACK } from "../../../talia-issues/tests/upstream/page-hosted.mjs";
import { PAGE, replies, servePage } from "../../../talia-pull-requests/tests/upstream/page-github.mjs";
import { PUBLISH, publishing, writeSignedInGh } from "../../../talia-pull-requests/tests/upstream/page-publish.mjs";
import { MERGE, mergeRuns, writeMergeGlab } from "../../../talia-pull-requests/tests/upstream/page-merge.mjs";
import { BITBUCKET, serveBitbucket } from "../../../talia-pull-requests/tests/upstream/page-bitbucket.mjs";

/** What the guard of the real `claude` lets through (`real-claude.mjs`). */
export const REAL = {
  model: "claude-haiku-5-5",
  commands: ["echo talia-42", "sleep 60"],
  titleModel: "claude-haiku-4-5",
};

const HELLO = "This is the second paragraph.";

/** What is in the conversation; the last one, as the message before may say the same. */
const said = (page, text) => page.getByRole("region", { name: "Conversation" }).getByText(text).last();

/**
 * Controls that a redesigned app has in another place or under another name
 * (`--look`). A step asks for what it wants done, the look knows where.
 */
const accountRow = (page) =>
  page.locator('[data-slot="settings-row"]').filter({ has: page.getByText("Account", { exact: true }) });

async function chooseMethod(page, part, name) {
  await part.getByRole("combobox", { name: "Sign-in method" }).click();
  await page.getByRole("option", { name }).click();
}

/** The address of a thread: its environment and itself. */
const inThread = (url) => url.pathname.split("/").filter(Boolean).length === 2;

const LOOKS = {
  upstream: {
    openThreads: (page) => page.getByRole("button", { name: "Toggle main sidebar" }).click(),
    closePanel: (page) => page.getByRole("button", { name: "Toggle right panel" }).click(),
    chooseNewWorktree: async (page) => {
      await page.getByRole("combobox", { name: "Workspace" }).click();
      await page.getByRole("option", { name: "New worktree" }).click();
    },
    openTerminal: (page) => page.getByRole("button", { name: "Toggle terminal drawer" }).click(),
    /** A page opened for the thread shows at once, in a window of its own. */
    showOpenedPage: async () => {},
    /** The panel beside the conversation offers a browser. */
    openBrowser: async (page) => {
      await page.getByRole("button", { name: "Toggle right panel" }).click();
      await page.getByRole("button", { name: /^Browser/ }).click();
    },
    /** From the launcher of an empty panel. */
    openDevices: async (page) => {
      await page.getByRole("button", { name: "Toggle right panel" }).click();
      await page.getByRole("group", { name: "Open a surface" }).getByRole("button", { name: /^Device/ }).click();
    },
    deviceSetup: (page) => page.getByRole("dialog", { name: "Set up devices" }),
    closeDeviceSetup: (page) =>
      page.getByRole("dialog", { name: "Set up devices" }).getByRole("button", { name: "Cancel" }).click(),
    /** The panel beside the conversation lists the agents of this thread. */
    openLineage: (page) => page.getByRole("button", { name: /Previous agents/ }).click(),
    /** What an agent's thread shows of whose it is. */
    parentNamed: (pane) => pane.getByText("Subagent of"),
    /** Closes the thread beside the conversation that is called `title`. */
    closeThreadPane: (page) =>
      page.getByTestId("side-thread-pane").getByRole("button", { name: "Close", exact: true }).click(),
    closeSideChat: (page) =>
      page.getByTestId("side-thread-pane").getByRole("button", { name: "Close side chat" }).click(),
    commitAndPush: (page) => page.getByRole("button", { name: "Commit & push", exact: true }).click(),
    committed: (page) => page.getByText(/^Committed [0-9a-f]{7}$/).waitFor(),
    pushed: (page) => page.getByText(/^Pushed [0-9a-f]{7} to /).waitFor(),
    /** The card shows the git actions only once asked to. */
    showGitActions: async (page) => {
      const actions = page.getByRole("button", { name: "Git action options" });
      if (!(await actions.isVisible())) {
        await page.getByRole("button", { name: /^Changes / }).click({ button: "right" });
        await page.getByRole("menuitemcheckbox", { name: "Git actions" }).click();
        await page.keyboard.press("Escape");
      }
    },
    /** Commits what is changed, pushes it and opens a pull request for it. */
    propose: async (page, term = "PR") => {
      await page.getByRole("button", { name: `Commit, push & ${term}`, exact: true }).click();
      await page.getByText(`Created ${term}`, { exact: true }).waitFor();
    },
    /** The open pull request, in a worktree. */
    checkOut: async (page) => {
      await page.getByRole("button", { name: "Check out", exact: true }).click();
      await page.getByRole("menuitem", { name: /^In a separate worktree/ }).click();
    },
    /** Fills the dialog that publishes a repository to GitHub. */
    publishTo: async (dialog, repository) => {
      await dialog.getByRole("radio", { name: /GitHub/ }).click();
      await dialog.getByRole("button", { name: "Next", exact: true }).click();
      await dialog.locator("#publish-repository-path").fill(repository);
    },
    /** With everything pushed the menu has nothing left, and its button is off. */
    nothingToOffer: (page) => page.getByRole("button", { name: "Git action options", disabled: true }).waitFor(),
    /** The composer has this list, and so has the panel beside it. */
    openBranches: (page) => page.getByRole("combobox", { name: /^Branch: / }).first().click(),
    /** Shows the lines of a file above its first hunk. */
    expandAbove: (page) => page.locator("[data-expand-button]").first().click(),
    /** The folder, in the editor of the server's machine. */
    openInEditor: (page) => page.getByRole("button", { name: "Open in VS Code" }).first().click(),
    chooseEditor: (page) => page.getByRole("button", { name: "Choose editor" }).first().click(),
    /** What a settings page shows: the settings are a page of their own. */
    settingsShown: (page) => page.locator("body"),
    /** The number of spans on the diagnostics page: a tile with the number under its name. */
    spanCount: (page) => page.getByText("Spans", { exact: true }).locator("xpath=../following-sibling::div"),
    /** An issue's page has the box for a comment at its end. */
    openIssueComment: async () => {},
    /** A verdict of the review box, which the composer switches to. */
    approve: async (page) => {
      await page.getByRole("button", { name: "Comment on pull request" }).click();
      await page.getByRole("button", { name: "Review", exact: true }).click();
      await page.getByLabel("Review verdict").click();
      await page.getByRole("option", { name: "Approve" }).click();
      await page.getByRole("button", { name: "Submit review" }).click();
    },
    closeIssue: async (page) => {
      await page.getByRole("button", { name: /^Issue state, Open/ }).first().click();
      await page.getByRole("menuitem", { name: "Closed" }).click();
      await page.getByRole("button", { name: /^Issue state, Closed/ }).first().waitFor();
    },
    /** The terminal is below the conversation, so both are in sight. */
    conversationTab: async () => {},
    showConversation: async () => {},
    showTerminal: async () => {},
    /** The thread that the welcome names is what the app opens. */
    welcomed: async (page) => {
      await page.waitForURL(inThread);
      await page.getByRole("heading", { name: "New thread" }).waitFor();
    },
    /** What a draft says of its project. */
    draftOf: (page, project) =>
      page.getByRole("heading", { name: /^What should we build in/ }).getByRole("combobox", { name: project, exact: true }),
    /** The rows of a process in the diagnostics page's lists. */
    processRows: (page, pid) => page.getByRole("row").filter({ has: page.getByRole("cell", { name: pid, exact: true }) }),
    /** The palette's field. */
    commandSearch: (page) => page.getByPlaceholder("Search commands, projects, and threads"),
    /** The page of workflows is left by going elsewhere. */
    closeWorkflows: async () => {},
    /** An account in the settings of the providers. */
    chooseProvider: (page, name) => page.getByRole("button", { name: `Select ${name}`, exact: true }).click(),
    /** Where a sign-in that runs shows its link and its fields. */
    signInPart: (page) => accountRow(page),
    startSignIn: async (page, action, method) => {
      if (method) await chooseMethod(page, page, method);
      await accountRow(page).getByRole("button", { name: action, exact: true }).click();
    },
    signedIn: (page) => accountRow(page).getByText(/^Signed in/).waitFor({ timeout: 30_000 }),
    /** An answer that a question offers, and the button that sends all answers. */
    offered: (page, answer) => page.getByRole("button", { name: new RegExp(`^${answer}`) }),
    submitAnswers: (page) => page.getByRole("button", { name: /^Submit/ }).click(),
    /** What the conversation says of a context that was made shorter. */
    compacted: "Context compacted",
  },
  redesign: {
    /** It stays on the page of a new tab; the thread is the one in the sidebar. */
    welcomed: async (page) => {
      await page.getByText("New thread", { exact: true }).first().click();
      await page.waitForURL(inThread);
    },
    offered: (page, answer) => page.getByRole("radio", { name: new RegExp(answer) }),
    submitAnswers: (page) => page.getByRole("button", { name: /^Submit answers/ }).click(),
    compacted: "Compacted",
    commandSearch: (page) => page.getByPlaceholder("Search threads, projects, and commands…"),
    /** It is a tab, which stays in front of the thread until it is closed. */
    closeWorkflows: async (page) => {
      const close = page.getByRole("button", { name: "Close Workflows" });
      await close.or(composer(page)).first().waitFor();
      if (await close.isVisible()) await close.click();
    },
    chooseProvider: (page, name) => page.getByRole("button", { name: `Configure ${name}`, exact: true }).click(),
    signInPart: (page) => page.getByRole("dialog", { name: /^(Sign in to|Connect) / }),
    /** In a dialog, which stays open when a sign-in fails. */
    startSignIn: async (page, action, method) => {
      const dialog = LOOKS.redesign.signInPart(page);
      if (!(await dialog.isVisible())) {
        await accountRow(page).getByRole("button", { name: action, exact: true }).click();
        // With nothing to choose from it starts at once.
        if (method === null) return;
      }
      if (method) await chooseMethod(page, dialog, method);
      await dialog.getByRole("button", { name: action, exact: true }).click();
    },
    signedIn: (page) => LOOKS.redesign.signInPart(page).getByRole("button", { name: "Done" }).click({ timeout: 30_000 }),
    /** The panel does not show the button for a new thread; the shortcut works there. */
    openInEditor: (page) => page.keyboard.press("ControlOrMeta+o"),
    /** The editors of another machine are in the menu of its row in the thread's card. */
    chooseEditor: async (page) => {
      await page.getByRole("button", { name: "network machine" }).first().click();
      await page.getByRole("menuitem", { name: "Open in…" }).click();
    },
    /** The settings are a dialog over the thread, whose card may still be loading behind it. */
    settingsShown: (page) => page.locator('[role="dialog"], [role="alertdialog"]'),
    /** A settings row, with the number beside its name and a line that holds no digit. */
    spanCount: (page) =>
      page.locator('[data-slot="settings-row"]').filter({ has: page.getByText("Spans", { exact: true }) }),
    /** The box for a comment on an issue opens from a button that floats over its page. */
    openIssueComment: (page) => page.getByRole("button", { name: "Add a comment" }).click(),
    /** A button in the head of the pull request, which asks before it does. */
    approve: async (page) => {
      await page.getByRole("button", { name: "Approve", exact: true }).first().click();
      await page.getByRole("button", { name: "Confirm approve?" }).first().click();
    },
    closeIssue: async (page) => {
      await page.getByRole("button", { name: "Actions", exact: true }).click();
      await page.getByRole("menuitem", { name: "Closed" }).click();
      await page.getByText("Closed", { exact: true }).first().waitFor();
    },
    /** In the headline, which only a screen reader hears. */
    draftOf: (page, project) => page.getByRole("heading", { name: `What should we build in ${project}?`, exact: true }),
    /** The process id is part of the name's cell. */
    processRows: (page, pid) =>
      page.getByRole("row").filter({ has: page.getByRole("cell", { name: new RegExp(`PID ${pid}$`) }) }),
    /**
     * A terminal tab in front hides the conversation and what is beside it. Its tab
     * has no name of its own, so it is remembered while it is in front.
     */
    conversationTab: (page) =>
      page.getByRole("button", { name: /^Thread actions for / }).getAttribute("data-layout-pane-tab"),
    showConversation: (page, tab) =>
      page.locator(`button[data-layout-pane-tab="${tab}"]`).filter({ visible: true }).click(),
    showTerminal: (page) =>
      page.locator("button[data-layout-pane-tab]").filter({ has: page.locator("svg.lucide-square-terminal") }).click(),
    expandAbove: (page) => page.getByText("19 unmodified lines").first().click(),
    openLineage: (page) => page.getByRole("button", { name: /Previous agents/ }).click(),
    parentNamed: (pane) => pane.getByText("Open parent"),
    closeThreadPane: (page, title) =>
      page.getByRole("region", { name: "Workspace panel" }).getByRole("button", { name: `Close ${title}` }).click(),
    /** The panel is a pane with tabs and goes with the last of them. */
    openThreads: (page) => page.getByRole("button", { name: "Toggle main sidebar" }).click(),
    closePanel: async (page) => {
      const panel = page.getByRole("region", { name: "Workspace panel" });
      while ((await panel.count()) > 0) {
        const tabs = panel.getByRole("button", { name: /^Close / });
        const before = await tabs.count();
        await tabs.first().click();
        await waitUntil(async () => (await tabs.count()) < before, "the tab is closed");
      }
    },
    chooseNewWorktree: async (page) => {
      // The one under the composer; the panel of a new project may show a second.
      await page.getByRole("button", { name: /^Workspace: / }).first().click();
      await page.getByRole("menuitemradio", { name: /^New worktree/ }).click();
    },
    /** A terminal is a tab like the others. */
    openTerminal: async (page) => {
      await page.getByRole("button", { name: "New tab" }).last().click();
      await page.getByRole("listitem").getByRole("button", { name: /^Terminal/ }).click();
    },
    /** A page opened for the thread waits in a tab. */
    showOpenedPage: (page, title) => page.getByText(title, { exact: true }).filter({ visible: true }).click(),
    openBrowser: async (page) => {
      await page.getByRole("button", { name: "New tab" }).last().click();
      await page.getByRole("listitem").getByRole("button", { name: /^Browser/ }).click();
    },
    openDevices: async (page) => {
      await page.getByRole("button", { name: "New tab" }).last().click();
      await page.getByRole("listitem").getByRole("button", { name: /^Device/ }).click();
    },
    /** The setup is what the new tab shows, not a dialog; closing the tab leaves it. */
    deviceSetup: (page) => page.getByRole("region", { name: "Workspace panel" }),
    closeDeviceSetup: (page) => LOOKS.redesign.closePanel(page),
    /** A side chat is a tab too; the button beside the tabs would delete it. */
    closeSideChat: (page) => LOOKS.redesign.closePanel(page),
    /** In the menu; no notice says that it worked, git does. */
    commitAndPush: async (page) => {
      await page.getByRole("button", { name: "Git action options" }).click();
      await page.getByRole("menuitem", { name: "Commit & push", exact: true }).click();
    },
    committed: async () => {},
    pushed: async () => {},
    showGitActions: (page) => LOOKS.upstream.showGitActions(page),
    /** It has no one control for all three: the menu has two. */
    propose: async (page, term = "PR") => {
      await LOOKS.redesign.commitAndPush(page);
      await page.getByRole("button", { name: "Git action options" }).click();
      // Enabled once the push is through.
      await page.getByRole("menuitem", { name: new RegExp(`^Create ${term}`) }).click();
    },
    checkOut: async (page) => {
      await page.getByRole("button", { name: "More pull request actions" }).click();
      await page.getByRole("menuitem", { name: /^Check out in a worktree/ }).click();
    },
    /** One page, with GitHub picked already and a field each for the owner and the name. */
    publishTo: async (dialog, repository) => {
      const [owner, name] = repository.split("/");
      await dialog.getByRole("textbox", { name: "Owner" }).fill(owner);
      await dialog.getByRole("textbox", { name: "Repository" }).fill(name);
    },
    /** It takes the menu away instead; what git says is checked above. */
    nothingToOffer: async () => {},
    /** One control for the branch and the workspace. */
    openBranches: (page) => page.getByRole("button", { name: /^Branch and workspace: / }).click(),
  },
};

export const looks = Object.keys(LOOKS);

/** The cleanup rule looks 2, 10 and 60 seconds after a change; a folder still in use at first goes later. */
const A_LATER_LOOK = 30_000;

async function waitUntil(done, what, limit = 10_000) {
  const until = Date.now() + limit;
  while (!(await done())) {
    if (Date.now() > until) throw new Error(`not in time: ${what}`);
    await delay(100);
  }
}

const composer = (page) => page.getByRole("textbox", { name: /^Message/ });

/**
 * Empties the composer. After a message is taken back the app is still at it on a
 * busy machine, and `fill("")` then left the words: the next ones joined them.
 */
async function empty(page) {
  await waitUntil(async () => {
    await composer(page).press("ControlOrMeta+a");
    await composer(page).press("Backspace");
    await delay(500);
    return (await composer(page).innerText()).trim() === "";
  }, "the composer is empty");
}

async function send(page, text) {
  await composer(page).click();
  await composer(page).pressSequentially(text);
  await page.getByRole("button", { name: "Submit message" }).click();
}

/**
 * The rows of the timeline as text, without times of day. A panel beside it that
 * is just closing still has the rows of its own thread.
 */
async function conversation(page) {
  const main = page.getByRole("region", { name: "Conversation" }).first();
  const read = () =>
    main.locator("[data-timeline-row-id]").evaluateAll((found) =>
      found.sort((a, b) => a.getBoundingClientRect().top - b.getBoundingClientRect().top).map((row) => row.innerText),
    );
  // The list draws the rows near the window only, and keeps them in no order.
  const size = page.viewportSize();
  await page.setViewportSize({ width: size.width, height: 8_000 });
  let rows;
  await waitUntil(async () => {
    const before = JSON.stringify(rows);
    await delay(300);
    rows = await read();
    return JSON.stringify(rows) === before;
  }, "every row is drawn");
  await page.setViewportSize(size);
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
async function addProject(walk) {
  await walk.page.getByRole("button", { name: "Add project" }).last().click();
  await addFolder(walk);
}

/** The rest of adding a project, from the choice of where it comes from. */
async function addFolder({ page, sandbox, settle, shoot }) {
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

/** The thread is called what the agent called it, not after the first message. */
async function title({ page, sandbox, shoot }) {
  const log = join(sandbox.dir, "real-claude.log");
  const given = () => readFileSync(log, "utf8").split("\n").find((line) => line.startsWith('{"title":'));
  // A run of the CLI of its own, beside the turn; the server gives it three minutes.
  await waitUntil(given, "the agent gave a title", 120_000);
  const { title } = JSON.parse(given());
  await page.getByText(title, { exact: true }).first().waitFor();
  await shoot("title");
}

/** A thread that starts with a link is titled with what the linked pull request says. */
async function titleOfALink(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const github = join(sandbox.dir, "github-title");
  mkdirSync(github);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  const body = { title: "The gate drops its token", body: "After an hour." };
  const refuse = { "GET /repos/acme/walk/issues/7": { status: 200, body } };
  writeFileSync(join(github, "github.json"), JSON.stringify({ refuse }));
  const close = await serveGitHub(socket, github);
  try {
    // The server asks `gh` for its socket once, as it starts.
    await walk.restart();
    await page.reload();
    await composer(page).waitFor();
    await newThread(walk);
    await send(page, "Take over https://github.com/acme/walk/pull/7");
    await said(page, HELLO).waitFor();
    // The fake agent names the thread after what it was told of the link.
    await page.getByText(`About ${body.title}`, { exact: true }).first().waitFor();
    await settle();
    await shoot("title-of-a-link");
  } finally {
    close();
  }
}

/** The agent uses a tool of the server's own: what it sends stands in the thread. */
async function sendToUser({ page, settle, shoot }) {
  const sentence = "The walk sends its regards.";
  const shown = page.getByRole("region", { name: "Conversation" }).getByText(sentence, { exact: true });
  await send(page, `Call the talia tool send_to_user once with exactly this message: ${sentence} Then answer with the single word: sent`);
  await said(page, /^sent\W*$/i).waitFor({ timeout: 90_000 });
  await shown.waitFor();
  await settle();
  await shoot("sent-to-user");
}

/**
 * The agent writes a widget for the phone's Home Screen with the server's own tool: the thread
 * says what was saved, and the server keeps it. The web app has no place that shows widgets.
 */
async function homeWidget({ page, sandbox, settle, shoot }) {
  const input = { title: "Walk", elements: [{ type: "text", text: "The walk was here", style: "metric" }] };
  await send(page, `PARITY CALL t3_widget_set ${JSON.stringify(input)}`);
  await said(page, /Saved\. On their phone/).waitFor({ timeout: 90_000 });
  const database = new DatabaseSync(join(sandbox.base, "userdata", "statev2.sqlite"), { readOnly: true });
  try {
    const kept = database.prepare("SELECT title, thread_id AS thread FROM home_widgets").all();
    assert.equal(kept.length, 1, "one widget");
    assert.equal(kept[0].title, "Walk");
    assert.ok(kept[0].thread, "it is of the thread that wrote it");
  } finally {
    database.close();
  }
  await settle();
  await shoot("home-widget");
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

/**
 * Gives each turn of a thread as many commands as `count(turn)` says, in place of
 * the one it ran: `echo <turn>-<row>`, for a server that is down.
 */
function moreCommands(sandbox, threadId, count) {
  const database = new DatabaseSync(join(sandbox.base, "userdata", "statev2.sqlite"));
  const table = "orchestration_v2_projection_turn_items";
  try {
    database.exec("BEGIN");
    const ran = database
      .prepare(`SELECT * FROM ${table} WHERE thread_id = ? AND json_extract(payload_json, '$.input') = 'cat build.log' ORDER BY ordinal`)
      .all(threadId);
    const names = Object.keys(ran[0]);
    const insert = database.prepare(`INSERT INTO ${table} (${names.join(", ")}) VALUES (${names.map(() => "?").join(", ")})`);
    const move = database.prepare(
      `UPDATE ${table} SET ordinal = ordinal + ?1, payload_json = json_set(payload_json, '$.ordinal', ordinal + ?1)
       WHERE run_id = ?2 AND ordinal > ?3`,
    );
    const remove = database.prepare(`DELETE FROM ${table} WHERE turn_item_id = ?`);
    ran.forEach((row, at) => {
      const turn = at + 1;
      move.run(count(turn), row.run_id, row.ordinal);
      remove.run(row.turn_item_id);
      for (let n = 1; n <= count(turn); n += 1) {
        const input = `echo ${turn}-${n}`;
        const own = { turn_item_id: `${row.turn_item_id}-${n}`, ordinal: row.ordinal + n };
        // The app shows what the agent says that a command does.
        const told = JSON.parse(row.payload_json.replaceAll("Show the log", input));
        const payload = { ...told, id: own.turn_item_id, ordinal: own.ordinal, input, output: "" };
        const made = { ...row, ...own, payload_json: JSON.stringify(payload) };
        insert.run(...names.map((name) => made[name]));
      }
    });
    database.exec("COMMIT");
    return ran.map((row) => row.run_id);
  } finally {
    database.close();
  }
}

/** Sends a message that runs a command, until the turn has ended. */
async function logTurn({ page, settle }, text) {
  await send(page, text);
  await said(page, text).waitFor();
  // The answers of the turns before say the same, and a message stands there before
  // its turn begins: the answer meant is the one below the message.
  await waitUntil(async () => {
    const asked = await said(page, text).boundingBox();
    const answers = await page.getByText("Read the log.", { exact: true }).all();
    const places = await Promise.all(answers.map((answer) => answer.boundingBox({ timeout: 1_000 }).catch(() => null)));
    return asked && places.some((place) => place && place.y > asked.y);
  }, `the answer to ${text}`, 30_000);
  await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
  await settle(400);
}

/**
 * A thread whose turns ran up to 200 commands: the server sends the finished ones
 * folded, and a fold brings all it hides when somebody opens it, whatever happens
 * to the thread and to the connection meanwhile.
 */
async function foldedWork(walk) {
  const { settle, shoot, sandbox, origin } = walk;
  const main = walk.page;
  const turns = 12;
  const count = (turn) => (turn % 3 === 1 ? 60 : 200);
  await newThread(walk);
  for (let turn = 1; turn <= turns; turn += 1) {
    await logTurn(walk, `PARITY LOG turn ${turn} of folds`);
  }
  const { pathname } = new URL(main.url());
  const threadId = decodeURIComponent(pathname.split("/").at(-1));
  let runs;
  await walk.restart(() => {
    runs = moreCommands(sandbox, threadId, count);
  });
  assert.equal(runs.length, turns);
  await main.goto(origin); // it holds the thread as it was

  const follow = (page) => {
    const seen = { said: "", opened: [] };
    page.on("websocket", (socket) =>
      socket.on("framereceived", ({ payload }) => {
        // A long answer comes in several frames.
        seen.said += String(payload);
      }),
    );
    page.on("response", (response) => {
      const url = new URL(response.url());
      if (url.pathname.endsWith("/history")) seen.opened.push(`${url.searchParams.get("view") ?? "older"} ${response.status()}`);
    });
    return seen;
  };
  const fold = (page, turn) => page.locator(`[data-timeline-row-id="turn-fold:${runs[turn - 1]}"]`).getByRole("button").first();
  /** The commands of an opened turn: its list draws those in sight, so it is scrolled from its first to its last. */
  const commands = async (page, turn) => {
    const list = page.getByRole("region", { name: "Tool calls" }).filter({ hasText: `echo ${turn}-` }).first();
    if ((await list.count()) === 0) return [];
    await list.evaluate((box) => box.scrollIntoView({ block: "center" }));
    const found = [];
    for (let at = 0, end = 1; at < end; at += 100) {
      await list.evaluate((box, at) => (box.scrollTop = at), at);
      await delay(60);
      const seen = await list.evaluate((box) => {
        // Rows out of sight may be anywhere: the list uses them again.
        const { top, bottom } = box.getBoundingClientRect();
        const rows = [...box.querySelectorAll('button, [role="button"]')]
          .map((row) => [row.getBoundingClientRect().top, row.innerText])
          .filter(([at]) => at > top - 10 && at < bottom);
        return { rows: rows.sort(([a], [b]) => a - b).map(([, text]) => text), end: box.scrollHeight - box.clientHeight + 100 };
      });
      end = seen.end;
      for (const text of seen.rows) {
        const [, of, n] = /echo (\d+)-(\d+)/.exec(text) ?? [];
        if (Number(of) === turn && !found.includes(Number(n))) found.push(Number(n));
      }
    }
    walk.detail(`turn ${turn}: ${found.length} commands, ${found[0]} to ${found.at(-1)}`);
    return found;
  };
  const all = (turn) => Array.from({ length: count(turn) }, (_, at) => at + 1);
  const shows = async (page, turn, why) => {
    let found;
    const read = async () => {
      // An opened fold has its commands in a group, which opens too.
      const group = page.getByRole("button", { name: /^Ran \d+ commands/, expanded: false });
      if (await group.count()) await group.first().click();
      found = await commands(page, turn);
      return found.length === count(turn);
    };
    await waitUntil(read, `every command of turn ${turn}, ${why}`, 30_000).catch(
      async (error) => {
        await shoot(`fold-of-turn-${turn}`, page);
        walk.detail(await page.getByRole("region", { name: "Conversation" }).ariaSnapshot());
        throw new Error(`${error.message}: found ${JSON.stringify(found)}`);
      },
    );
    assert.deepEqual(found, all(turn), `turn ${turn} in its order, ${why}`);
  };

  const line = await lineTo(walk.port);
  const page = await walk.open(await main.context().cookies(), line.origin);
  try {
    const seen = follow(page);
    const here = page.getByRole("region", { name: "Conversation" });
    await page.goto(`${line.origin}${pathname}`);
    await said(page, `turn ${turns} of folds`).waitFor();
    await settle();
    await shoot("folded", page);
    const times = (words) => seen.said.split(words).length - 1;
    // What only the snapshot of a thread says.
    const snapshots = () => times('"hasMoreHistory":');
    const folds = times('"deferredWork":');
    walk.detail(`opened with ${snapshots()} snapshots and ${folds} folds in ${seen.said.length} characters; ${seen.opened}`);
    assert.ok(snapshots() === 1 && folds > 0, "the socket sends finished work folded");
    assert.ok(!seen.said.includes("echo 12-100"), "and not what a fold hides");

    /**
     * The list draws the rows near the window only, and one drawn outside it is dropped
     * again when the scrolling stops: the fold's row has to be in the window.
     */
    const scrollTo = async (turn, by) => {
      await here.hover();
      const top = () => fold(page, turn).evaluateAll(([row]) => row?.getBoundingClientRect().top);
      const inWindow = (at) => at > 50 && at < page.viewportSize().height - 200;
      let at = await top();
      for (let time = 0; time < 200 && !inWindow(at); time += 1) {
        await page.mouse.wheel(0, at === undefined ? by : at - 300);
        await delay(100);
        at = await top();
      }
      assert.ok(inWindow(at), `the fold of turn ${turn} is not scrolled to: it is at ${at}`);
    };

    // A fold of a turn in sight.
    await fold(page, 12).click();
    await shows(page, 12, "opened");
    // Reading the rows makes the window tall, which brings older pages too.
    const ofWork = () => seen.opened.filter((one) => one.startsWith("work"));
    assert.ok(ofWork().length > 0 && ofWork().every((one) => one === "work 200"), `pages: ${seen.opened}`);
    await shoot("fold-open", page);

    // A turn while it and one before it are open. The app closes the newest turn's when
    // another turn begins, on upstream's server too.
    // A click scrolls to the row and takes it anew when the list has drawn it again;
    // holding the row for a scroll of its own fails then.
    await fold(page, 9).click();
    await shows(page, 9, "opened");
    const outside = async (at = page) => (await conversation(at)).filter((text) => !/^(Worked for|Ran \d+ commands|echo )/.test(text));
    const open = async (turn) => {
      const already = (await fold(page, turn).getAttribute("aria-expanded")) === "true";
      if (!already) await fold(page, turn).click();
      walk.detail(`the fold of turn ${turn} was ${already ? "open" : "closed"}`);
    };
    const before = await outside();
    await send(page, "Hello while a fold is open");
    await said(page, "Hello while a fold is open").waitFor();
    await here.getByText(HELLO).last().waitFor();
    await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
    await settle();
    const after = await outside();
    assert.deepEqual(after.slice(0, before.length), before, "a new turn leaves what was there");
    for (const turn of [9, 12]) {
      await open(turn);
      await shows(page, turn, "after a new turn");
    }

    // The same page anew, and up to the thread's first turns in older pages, folded too.
    await page.reload();
    await said(page, "Hello while a fold is open").waitFor();
    await settle();
    seen.opened = [];
    await scrollTo(2, -1_500);
    await settle(1_000);
    await shoot("fold-older", page);
    assert.ok(seen.opened.includes("older 200"), `pages: ${seen.opened}`);
    await fold(page, 2).click();
    await shows(page, 2, "from an older page");
    walk.detail(`loaded ${seen.opened}`);
    assert.ok(seen.opened.every((one) => one.endsWith(" 200")), `pages: ${seen.opened}`);

    // The line is cut while a fold is being opened, and so much happens meanwhile that
    // the stream begins with a snapshot when it is back. The page of the fold comes then.
    let release;
    const held = new Promise((done) => (release = done));
    let asked = 0;
    await page.route(/\/history\?.*view=work/, async (route) => {
      asked += 1;
      if (asked === 1) await held;
      await route.continue();
    });
    await scrollTo(11, 500);
    await fold(page, 11).click();
    await waitUntil(() => asked === 1, "the page asks for the fold");
    line.sleep();
    await page.context().setOffline(true);
    await main.goto(`${origin}${pathname}`);
    for (let turn = 1; turn <= 5; turn += 1) {
      await logTurn(walk, `PARITY LOG turn ${turn} without the other page`);
    }
    const earlier = snapshots();
    line.wake();
    await page.context().setOffline(false);
    await waitUntil(() => snapshots() > earlier, "the stream begins with a snapshot", 60_000);
    await settle();
    walk.detail(`back with ${snapshots() - earlier} snapshots, and the fold was asked for ${asked} times`);
    release();
    await settle();
    await shoot("fold-after-a-snapshot", page);
    // The app may say that the work changed, and asks for another click.
    const again = page.getByRole("button", { name: /Click to retry/ });
    const changed = await again.count();
    walk.detail(`the page ${changed ? "asks to load the fold again" : "says nothing of the fold"}, asked for ${asked} times`);
    if (changed) await again.first().click();
    await shows(page, 11, "opened again after a snapshot");
    await settle();
    await shoot("fold-again", page);
    await page.getByRole("button", { name: "Scroll to end" }).click();
    await said(page, "PARITY LOG turn 5 without the other page").waitFor();
    let [mine, there] = [];
    await waitUntil(async () => {
      [mine, there] = [await outside(), await outside(main)];
      return mine.length === there.length;
    }, "both pages have loaded the thread", 30_000).catch(() => {});
    assert.deepEqual(mine, there, "both pages show the whole thread");
    assert.ok(there.includes("PARITY LOG turn 1 of folds"));
  } finally {
    await page.context().close();
    line.close();
  }
}

/**
 * Brings the list of threads to the front and answers its button for a new one. A
 * reload can keep the sidebar put away: it is still there, off to the side of the window.
 */
async function showThreads({ page, look }) {
  const button = page.getByRole("navigation", { name: "Threads" }).getByRole("button", { name: "New thread" });
  await button.waitFor();
  if ((await button.boundingBox()).x < 0) await LOOKS[look].openThreads(page);
  await waitUntil(async () => (await button.boundingBox())?.x >= 0, "the sidebar");
  return button;
}

/**
 * Opens a new thread of Claude in the walk's own project, whatever is open now and
 * whatever projects and agents the steps before left behind.
 */
async function newThread(walk, { account = "Claude" } = {}) {
  const { page, sandbox } = walk;
  await (await showThreads(walk)).click();
  // With more projects than one the button asks for one, or takes one by itself.
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  if (!(await page.getByRole("option", { name: /^No project/ }).isVisible())) {
    await page.keyboard.press("ControlOrMeta+k");
    await page.getByRole("option", { name: /^New thread in\.\.\./ }).click();
  }
  await page.getByRole("option").filter({ has: page.getByText(sandbox.project, { exact: true }) }).click();
  // The palette gives the focus back as it goes, which closes a menu opened meanwhile.
  await page.getByRole("dialog").filter({ has: page.getByRole("option") }).waitFor({ state: "detached" });
  // The draft of that project, and no longer what was open.
  // A project is named after its folder, unless its home gave it another title.
  await LOOKS[walk.look].draftOf(page, sandbox.title ?? basename(sandbox.project)).waitFor();
  await composer(page).waitFor();
  // A draft keeps the agent of the thread before it.
  if (account) await pickAccount(walk, account);
}

async function choose({ page }, access) {
  await page.getByRole("button", { name: /^Permissions:/ }).click();
  await page.getByRole("menuitemradio", { name: access, exact: true }).click();
  await page.getByRole("button", { name: `Permissions: ${access}` }).waitFor();
}

/** The agent asks before a command; one is allowed, one is not. */
async function permission(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await choose(walk, "Supervised");
  await send(page, "PARITY TOOL please");
  const approve = page.getByRole("button", { name: /^(Approve|Allow)/ }).first();
  await approve.waitFor();
  await settle(800);
  await shoot("permission");
  await approve.click();
  await said(page, "The command ran.").waitFor();
  await approve.waitFor({ state: "hidden" });
  await send(page, "PARITY TOOL once more");
  const decline = page.getByRole("button", { name: /^(Decline|Deny)/ }).first();
  await decline.waitFor();
  await decline.click();
  await said(page, "The command was refused.").waitFor();
  await settle();
  await shoot("permission-answered");
}

/** An MCP server of Claude's asks the person; one request is approved, one declined. */
async function elicitation(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  const answer = (name) => page.getByRole("button", { name, exact: true }).first();
  await send(page, "PARITY ELICIT please");
  await answer("Approve").waitFor();
  await page.getByText('Create the ticket "Parity"?').first().waitFor();
  await page.getByText("tickets", { exact: true }).first().waitFor();
  await settle(800);
  await shoot("mcp-question");
  await answer("Approve").click();
  await said(page, "The server was told accept.").waitFor();
  await answer("Approve").waitFor({ state: "hidden" });
  await send(page, "PARITY ELICIT once more");
  await answer("Decline").click();
  await said(page, "The server was told decline.").waitFor();
  await settle();
  await shoot("mcp-question-answered");
}

/** One pixel, red. */
const PICTURE = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==",
  "base64",
);

/**
 * A picture goes with the first message and with one after it, and both are
 * still there when the page opens again.
 */
async function image(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  const shown = () =>
    page
      .getByRole("region", { name: "Conversation" })
      .locator("img")
      .evaluateAll((all) => all.filter((one) => one.naturalWidth === 1 && one.naturalHeight === 1).length);
  const attach = async (name) => {
    const file = { name, mimeType: "image/png", buffer: PICTURE };
    await page.locator("input[type=file]").first().setInputFiles(file);
    await settle(800);
  };
  const answers = page.getByRole("region", { name: "Conversation" }).getByText(HELLO);

  await attach("red.png");
  await shoot("image-attached");
  await send(page, "What is on this picture?");
  await answers.first().waitFor();
  await settle();
  assert.equal(await shown(), 1, "the picture in the first message");
  await attach("again.png");
  await send(page, "And on this one?");
  await answers.nth(1).waitFor();
  await settle();
  await shoot("images-sent");
  assert.equal(await shown(), 2, "a picture in each message");
  await page.reload();
  await answers.nth(1).waitFor();
  await settle();
  assert.equal(await shown(), 2, "the pictures after a reload");
}

/** A document goes with a message, and the agent is told where its text is. */
async function attachedDocument(walk) {
  const { page, sandbox, settle, shoot } = walk;
  await newThread(walk);
  const buffer = readFileSync(new URL("../../../talia-web/tests/fixtures/documents/hello.docx", import.meta.url));
  const mimeType = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
  await page.locator("input[type=file]").first().setInputFiles({ name: "hello.docx", mimeType, buffer });
  await settle(800);
  await shoot("document-attached");
  const asked = "What does this document say?";
  await send(page, asked);
  await said(page, HELLO).waitFor();
  await settle();
  await shoot("document-sent");
  const prompt = readFileSync(sandbox.claudeLog, "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line).prompt)
    // The composer's chip for the file stands before what was typed.
    .findLast((text) => text?.includes(asked));
  const [, text] = / \(text extracted to: (.+)\)\]$/.exec(prompt ?? "") ?? [];
  assert.ok(text, `the agent is told where the text is: ${prompt}`);
  assert.equal(readFileSync(text, "utf8"), "Hello from a document");
}

/** This machine is one network with the server, so a file past the usual cap of 50 MB goes. */
async function largeDocument(walk) {
  const { page, sandbox, settle, shoot } = walk;
  await newThread(walk);
  const path = join(sandbox.tmp, "large.bin");
  const size = 50 * 1024 * 1024 + 1;
  writeFileSync(path, Buffer.alloc(size, 7));
  await page.locator("input[type=file]").first().setInputFiles(path);
  await settle(1500);
  await shoot("large-attached");
  const asked = "Keep this large file.";
  await send(page, asked);
  await said(page, HELLO).waitFor({ timeout: 60_000 });
  await settle();
  await shoot("large-sent");
  const attachments = join(sandbox.base, "userdata", "attachments");
  const stored = readdirSync(attachments).filter((name) => statSync(join(attachments, name)).size === size);
  assert.ok(stored.length > 0, `the file is kept: ${readdirSync(attachments)}`);
  rmSync(path);
}

/** A theme published beside the server brings its background image. */
async function themeBackground(walk) {
  const { page, sandbox, origin, settle, shoot } = walk;
  const themes = join(sandbox.base, "userdata", "themes");
  const colors = { background: "#1d2433" };
  const variants = { light: { background: "#f4f1ea" }, dark: colors };
  const theme = { version: 1, name: "Shop", appearance: "dark", canvas: "#1d2433", accent: "#e8913a", variants };
  mkdirSync(themes, { recursive: true });
  writeFileSync(join(themes, "shop.png"), PICTURE);
  writeFileSync(join(themes, "shop.json"), JSON.stringify(theme));
  await page.goto(`${origin}/settings/appearance`);
  await page.locator('[data-theme-library-card="shop"]').click();
  const image = () =>
    page.evaluate(() => document.documentElement.style.getPropertyValue("--theme-background-image"));
  await waitUntil(async () => (await image()).startsWith('url("blob:'), "the theme's background is shown");
  await settle();
  await shoot("theme-background");
  rmSync(join(themes, "shop.json"));
  rmSync(join(themes, "shop.png"));
  await waitUntil(async () => (await image()) === "", "the theme is gone again");
  await page.goto(origin);
}

/** A file of the project is found by its name and named in the message. */
async function mention(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await composer(page).click();
  await composer(page).pressSequentially("Look at @READ");
  const found = page.getByRole("option", { name: /README\.md/ }).first();
  await found.waitFor();
  await shoot("file-found");
  await found.click();
  await page.getByRole("button", { name: "Submit message" }).click();
  await said(page, HELLO).waitFor();
  await settle();
  await shoot("file-named");
  assert.equal(await said(page, /README\.md/).count(), 1, "the file in the message");
}

/** What the agent changed in its turn, down to the line. */
async function changes(walk) {
  const { page, sandbox, settle, shoot } = walk;
  // A step before may have written the same file, which then would not change.
  rmSync(join(sandbox.project, "parity.txt"), { force: true });
  await newThread(walk);
  await send(page, "PARITY WRITE a file");
  await said(page, "Wrote parity.txt.").waitFor();
  await settle();
  await page.getByRole("button", { name: /^Worked for/ }).last().click();
  await page.getByRole("button", { name: "Changed 1 file" }).click();
  await page.getByRole("button", { name: "Open diff" }).click();
  // At first the panel shows what the tool said, which for this agent is no diff.
  const panel = page.getByRole("region", { name: "Workspace panel" });
  await panel.getByText("Tool call").click();
  await page.getByRole("menuitemradio", { name: "Latest turn" }).click();
  const file = panel.getByText("parity.txt", { exact: true }).first();
  await file.waitFor();
  await file.click();
  await panel.getByText(/^\s*parity\s*$/).first().waitFor();
  await shoot("changed-file");
  await LOOKS[walk.look].closePanel(page);
}

/**
 * The app asks about the folder while a message is typed, and the server makes the turn's first
 * checkpoint ready then. What changes after that and before the message is sent is not the turn's.
 */
async function changedWhileTyping(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const [written, byHand] = ["parity.txt", "by-hand.txt"].map((name) => join(sandbox.project, name));
  rmSync(written, { force: true });
  await newThread(walk);
  await composer(page).click();
  await composer(page).pressSequentially("PARITY ");
  await delay(1_000);
  writeFileSync(byHand, "by hand\n");
  await composer(page).pressSequentially("WRITE a file");
  await page.getByRole("button", { name: "Submit message" }).click();
  await said(page, "Wrote parity.txt.").waitFor();
  await settle();
  await page.getByRole("button", { name: /^Worked for/ }).last().click();
  await page.getByRole("button", { name: "Changed 1 file" }).click();
  await shoot("its-own-change");
  rmSync(byHand);
}

async function openSettings(walk, name) {
  const { page } = walk;
  const settings = page.getByRole("button", { name: "Settings", exact: true });
  // The step before may have left a page that has no sidebar, or one not drawn yet. Only the
  // sidebar is waited for: a browser with no thread to show has no message box (redesign).
  if (!(await settings.isVisible())) {
    await page.goto(walk.origin);
    // The pull requests page may come back in front, whose sidebar has a way back in
    // place of the settings, and which has no message box to close them to (redesign).
    const back = page.getByRole("listitem").getByRole("button", { name: "Back", exact: true });
    await settings.or(back).first().waitFor();
    // The list is drawn anew while the app loads, and a click into that is lost.
    await walk.settle();
    if (await back.isVisible()) await newThread(walk);
  }
  await settings.click();
  await page.getByRole("button", { name, exact: true }).click();
}

async function closeSettings({ page }) {
  await page.getByRole("button", { name: "Close", exact: true }).click();
  // The page behind is seen through the closing dialog, and the address stays in the settings
  // until that has gone: a reload now would open them again.
  await page.getByRole("dialog").waitFor({ state: "detached" });
  await page.waitForURL((url) => !url.pathname.startsWith("/settings"));
  await composer(page).waitFor();
}

async function set({ page }, setting, value) {
  await page.getByRole("combobox", { name: setting, exact: true }).click();
  // An option's name goes on with what it means.
  await page.getByRole("option", { name: new RegExp(`^${value}`) }).click();
}

/** A setting of the server counts for the next thread and outlives the server. */
async function settings(walk) {
  const { page, settle, shoot } = walk;
  const setting = "Default permissions";
  await openSettings(walk, "Threads");
  await set(walk, setting, "Supervised");
  await settle(800);
  await shoot("setting-changed");
  await walk.restart();
  await page.reload();
  const chosen = page.getByRole("combobox", { name: setting, exact: true });
  await chosen.waitFor();
  await settle();
  assert.equal((await chosen.innerText()).trim(), "Supervised", "the setting after a restart");
  await closeSettings(walk);
  await newThread(walk);
  await page.getByRole("button", { name: "Permissions: Supervised" }).waitFor();
  await shoot("setting-kept");
  await openSettings(walk, "Threads");
  await set(walk, setting, "Full access");
  await closeSettings(walk);
}

/**
 * The Usage page asks which agents it may read, and then adds up what their
 * transcripts hold. The transcript is made up: the scripted agent writes none.
 */
async function usagePage(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const folder = join(sandbox.home, ".claude", "projects", "usage-walk");
  mkdirSync(folder, { recursive: true });
  const line = {
    type: "assistant",
    timestamp: new Date().toISOString(),
    sessionId: "usage-walk",
    requestId: "usage-walk",
    message: { id: "usage-walk", model: "claude-usage-walk", usage: { input_tokens: 4_000_000, output_tokens: 1_000 } },
  };
  writeFileSync(join(folder, "a.jsonl"), `${JSON.stringify(line)}\n`);
  await home(walk);
  await page.getByRole("button", { name: "Usage", exact: true }).click();
  await page.getByRole("heading", { name: "Show agent usage?" }).waitFor();
  await shoot("usage-asked");
  await page.getByRole("button", { name: "Allow", exact: true }).click();
  // The page opens on the limits; the transcripts are under the tokens.
  await page.getByRole("button", { name: "Tokens", exact: true }).click();
  await page.getByText(/claude-usage-walk/i).first().waitFor({ timeout: 30_000 });
  await settle();
  await shoot("usage");
  await page.getByRole("button", { name: "Close", exact: true }).click();
  await composer(page).waitFor();
}

/** One thread answers while another one works, and each keeps its own. */
async function twoThreads(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "PARITY HOLD the first thread");
  await said(page, "Holding until interrupted.").waitFor();
  await page.waitForURL((url) => !url.pathname.startsWith("/draft/"));
  const first = page.url();
  await newThread(walk);
  await send(page, "Hello from the second thread");
  await said(page, HELLO).waitFor();
  await settle();
  await shoot("second-thread");
  assert.equal(await page.getByRole("button", { name: "Stop generation" }).count(), 0, "the second thread is done");
  assert.equal(await said(page, "PARITY HOLD the first thread").count(), 0, "nothing of the first thread");
  await page.goto(first);
  await said(page, "Holding until interrupted.").waitFor();
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();
  await shoot("first-thread");
  assert.equal(await said(page, "Hello from the second thread").count(), 0, "nothing of the second thread");
}

/** The app's own page, whatever the step before left: not all of its pages have the sidebar. */
async function home({ page, origin, settle }) {
  await page.goto(origin);
  await composer(page).waitFor();
  // The list is drawn anew while the app loads, and a click into that is lost.
  await settle();
}

/** What a message does that is sent while the agent works. */
async function followUp(walk, does) {
  await openSettings(walk, "Chat");
  await set(walk, "Follow-up behavior", does);
  await closeSettings(walk);
}

/** A message sent while the agent works joins what it is doing. */
async function steer(walk) {
  const { page, settle, shoot } = walk;
  await followUp(walk, "Steer");
  await newThread(walk);
  await send(page, "PARITY HOLD until I say more");
  await said(page, "Holding until interrupted.").waitFor();
  await composer(page).click();
  await composer(page).pressSequentially("That is all");
  await page.getByRole("button", { name: "Steer message" }).click();
  await said(page, HELLO).waitFor();
  await settle();
  await shoot("joined");
  assert.equal(await said(page, "That is all").count(), 1, "the message is in the conversation");
  assert.equal(await page.getByRole("button", { name: "Stop generation" }).count(), 0, "the turn is over");
  assert.equal(await page.getByRole("region", { name: /queued message/ }).count(), 0, "nothing is queued");
}

/** A message sent while the agent works waits for its turn. */
async function queue(walk) {
  const { page, settle, shoot } = walk;
  await followUp(walk, "Queue");
  await newThread(walk);
  await send(page, "PARITY HOLD for a while");
  await said(page, "Holding until interrupted.").waitFor();
  await composer(page).click();
  await composer(page).pressSequentially("The message that waits");
  await page.getByRole("button", { name: "Queue message" }).click();
  await settle(1_000);
  await shoot("queued");
  await page.getByRole("region", { name: "1 queued message" }).waitFor();
  assert.equal(await said(page, HELLO).count(), 0, "it waits");
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();
  // A stop holds the queue; the next one goes when told to.
  assert.equal(await said(page, HELLO).count(), 0, "it still waits");
  await page.getByRole("button", { name: /^Send now/ }).click();
  await said(page, HELLO).waitFor();
  await settle();
  await shoot("queued-sent");
  assert.equal(await page.getByRole("region", { name: /queued message/ }).count(), 0, "the queue is empty");
}

/** For the last step: what the open thread looks like now. */
async function remember({ page, kept }, name) {
  await page.waitForURL((url) => !url.pathname.startsWith("/draft/"));
  kept.push({ name, address: page.url(), rows: await conversation(page) });
}

/** Takes the last message back, and the files of its turn too if `button` says so. */
async function takeBack(walk, button, picture, { prompt = /PARITY WRITE a file to take back/, notice } = {}) {
  const { page, settle, shoot } = walk;
  await page.getByRole("button", { name: "Edit from here" }).last().click();
  const dialog = page.getByRole("alertdialog", { name: "Edit from here?" });
  await dialog.waitFor();
  await shoot(`${picture}-question`);
  await dialog.getByRole("button", { name: button }).click();
  // It is gone again after a few seconds.
  if (notice) await page.getByText(notice).first().waitFor();
  await dialog.waitFor({ state: "hidden" });
  await said(page, "Wrote parity.txt.").waitFor({ state: "hidden" });
  await settle();
  await shoot(picture);
  assert.match(await composer(page).innerText(), prompt, "the prompt is back in the composer");
  await empty(page);
}

/** The folders of the worktrees, by the project's file in each. */
function worktrees({ sandbox }) {
  const root = join(sandbox.base, "worktrees");
  const files = existsSync(root) ? readdirSync(root, { recursive: true }) : [];
  return files.filter((name) => name.endsWith("/README.md")).map((name) => join(root, dirname(name)));
}

/** Starts a thread in a worktree of its own and returns the folder. */
async function inNewWorktree(walk, text, answer) {
  const { page, settle } = walk;
  const before = worktrees(walk);
  await newThread(walk);
  await LOOKS[walk.look].chooseNewWorktree(page);
  await send(page, text);
  await said(page, answer).waitFor();
  await settle();
  const made = worktrees(walk).filter((folder) => !before.includes(folder));
  assert.equal(made.length, 1, "one worktree more");
  return made[0];
}

/** A worktree that could not be made is tried again, and the message goes out then. */
async function retriedWorktree(walk) {
  const { page, sandbox, settle, shoot } = walk;
  // git fails a new worktree with what this hook answers.
  const hook = join(sandbox.project, ".git/hooks/post-checkout");
  mkdirSync(dirname(hook), { recursive: true });
  writeFileSync(hook, "#!/bin/sh\nexit 1\n", { mode: 0o755 });
  try {
    await newThread(walk);
    await LOOKS[walk.look].chooseNewWorktree(page);
    await send(page, "PARITY AGENT");
    const retry = page.getByRole("button", { name: "Retry", exact: true }).first();
    await retry.waitFor({ timeout: 30_000 });
    await settle();
    await shoot("worktree-failed");
    rmSync(hook);
    await retry.click();
    await said(page, "The agent found one file.").waitFor({ timeout: 30_000 });
    await settle();
  } finally {
    rmSync(hook, { force: true });
  }
}

/**
 * A message is taken back, once with what the agent did to a file and once
 * without it, and the thread goes on from there. The app offers the first only
 * to a thread with a worktree of its own, and makes that again if it is missing.
 */
async function undo(walk) {
  const { page, settle } = walk;
  const folder = await inNewWorktree(walk, "Hello before the undo", HELLO);
  const file = join(folder, "parity.txt");
  const readme = join(folder, "README.md");
  const committed = readFileSync(readme, "utf8");
  const before = await conversation(page);

  const write = async () => {
    // An edit of one's own since the last turn: taken back with the files too.
    writeFileSync(readme, "my own words\n");
    await send(page, "PARITY WRITE a file to take back");
    await said(page, "Wrote parity.txt.").waitFor();
    await settle();
    assert.equal(readFileSync(file, "utf8"), "parity\n", "the agent wrote the file");
  };
  await write();
  await takeBack(walk, "Revert files too", "undone-with-files");
  assert.ok(!existsSync(file), "the agent's file is gone from the disk");
  assert.equal(readFileSync(readme, "utf8"), committed, "the changed file is as it was");
  assert.deepEqual(await conversation(page), before, "the conversation is as it was");

  await write();
  await takeBack(walk, "Revert and keep changes", "undone-without-files");
  assert.equal(readFileSync(file, "utf8"), "parity\n", "the file stays as the agent left it");
  assert.equal(readFileSync(readme, "utf8"), "my own words\n", "and so does the other");
  assert.deepEqual(await conversation(page), before, "the conversation is as it was, again");

  // What this turn leaves is what the undos below bring back.
  writeFileSync(file, "of the turn before\n");
  await send(page, "PARITY TOOL after the undo");
  await approveIfAsked(page, "The command ran.");
  await settle();

  const ignored = join(folder, "ignored.local");
  appendFileSync(join(walk.sandbox.project, ".git/info/exclude"), "ignored.local\n");
  const backAgain = async (picture) => {
    await takeBack(walk, "Revert files too", picture);
    assert.ok(existsSync(join(folder, ".git")), "the worktree is a checkout again");
    assert.equal(readFileSync(file, "utf8"), "of the turn before\n", "with the file of the turn before");
    assert.equal(readFileSync(readme, "utf8"), "my own words\n", "and with the edit of that time");
    const aside = readdirSync(dirname(folder)).filter((name) => name.includes("replaced-"));
    assert.deepEqual(aside, [], "nothing is left set aside");
  };
  await write();
  rmSync(folder, { recursive: true });
  await backAgain("undone-without-worktree");

  // As a removal leaves it that could not delete everything.
  await write();
  writeFileSync(ignored, "mine\n");
  rmSync(join(folder, ".git"));
  await backAgain("undone-without-checkout");
  assert.equal(readFileSync(ignored, "utf8"), "mine\n", "the ignored file is still there");
  await remember(walk, "undo");
}

/** The scripted agent asks for its command even with full access. */
async function approveIfAsked(page, answer) {
  const approve = page.getByRole("button", { name: /^(Approve|Allow)/ }).first();
  await approve.or(said(page, answer)).first().waitFor();
  if (await approve.isVisible()) await approve.click();
  await said(page, answer).waitFor();
}

/** A thread gets a worktree of its own, and the agent works in it. */
async function worktree(walk) {
  const { page, sandbox, shoot } = walk;
  rmSync(join(sandbox.project, "parity.txt"), { force: true });
  const folder = await inNewWorktree(walk, "PARITY WRITE a file", "Wrote parity.txt.");
  await shoot("worktree");
  assert.equal(readFileSync(join(folder, "parity.txt"), "utf8"), "parity\n", "the agent works in the worktree");
  assert.ok(!existsSync(join(sandbox.project, "parity.txt")), "the project's own folder is untouched");
  await page.getByRole("combobox", { name: /^Branch: (?!main$|Select ref$)/ }).waitFor();
  await remember(walk, "worktree");
}

/**
 * The first start in a folder opens a new thread there, which the welcome names
 * (`bootstrapProjectId`, `bootstrapThreadId`).
 */
async function firstStart(walk) {
  const other = await walk.another("started in a folder", { start: true });
  const page = await walk.open(undefined, other.origin);
  const theirs = { ...walk, page, origin: other.origin, token: other.token, sandbox: other.sandbox };
  theirs.shoot = (name) => walk.shoot(`first-start-${name}`, page);
  await signIn(theirs);
  await LOOKS[walk.look].welcomed(page);
  await walk.settle();
  await theirs.shoot("thread");
  const thread = page.url();
  // The next start opens the thread that is there, and makes no second one.
  await other.restart();
  await page.goto(`${other.origin}/`);
  await LOOKS[walk.look].welcomed(page);
  assert.equal(page.url(), thread);
  await walk.settle();
  await theirs.shoot("again");
}

/** New worktrees are made where the setting says (`worktreesDirectory`). */
async function worktreeLocation(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const chosen = join(sandbox.dir, "chosen-trees");
  await openSettings(walk, "Worktrees");
  const location = page.getByRole("textbox", { name: "Worktree location" });
  await location.fill(chosen);
  await location.blur();
  await settle(800);
  await shoot("worktree-location");
  await closeSettings(walk);
  await newThread(walk);
  await LOOKS[walk.look].chooseNewWorktree(page);
  await send(page, "Hello from a worktree kept elsewhere");
  await said(page, HELLO).waitFor();
  await settle();
  const git = ["worktree", "list", "--porcelain"];
  const listed = execFileSync("git", git, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const there = `worktree ${realpathSync(chosen)}/`;
  assert.ok(listed.split("\n").some((line) => line.startsWith(there)), `a worktree there: ${listed}`);
  await openSettings(walk, "Worktrees");
  await location.fill("");
  await location.press("Tab");
  await settle(800);
  await closeSettings(walk);
}

/**
 * While an agent works the machine is kept awake, here by the sandbox's own
 * `systemd-inhibit`, which notes what it is asked.
 */
async function staysAwake(walk) {
  const { page, sandbox } = walk;
  await newThread(walk);
  await send(page, "PARITY HOLD and stay awake");
  const stop = page.getByRole("button", { name: "Stop generation" });
  await stop.waitFor();
  const log = join(sandbox.dir, "inhibit.log");
  const until = Date.now() + 30_000;
  while (!(existsSync(log) && readFileSync(log, "utf8").includes("--what=sleep"))) {
    assert.ok(Date.now() < until, "the machine is kept awake");
    await page.waitForTimeout(100);
  }
  await stop.click();
  await stop.waitFor({ state: "hidden" });
}

/**
 * A drive path such as Windows writes it is a link only where the server opens
 * it (`windowsDrivePaths`), which a Linux machine outside WSL does not.
 */
async function drivePath(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "Nothing is at C:\\talia\\notes.txt on this machine");
  const conversation = page.getByRole("region", { name: "Conversation" });
  await conversation.getByText(HELLO).last().waitFor();
  await settle();
  await shoot("drive-path");
  await conversation.getByText(/Nothing is at C:\\talia\\notes\.txt on this machine/).waitFor();
  const links = conversation.locator("a, button").filter({ hasText: "notes.txt" });
  assert.equal(await links.count(), 0, "the drive path is text");
}

/**
 * A server of the agent's own that was turned off is turned on again in the
 * settings, by its name alone (`agentMcpServerUpdates`).
 */
async function agentServerBack(walk) {
  const { page, origin, sandbox, settle, shoot, calls } = walk;
  const agent = join(sandbox.home, ".claude.json");
  const settingsFile = join(sandbox.base, "userdata", "settings.json");
  const before = existsSync(agent) ? readFileSync(agent, "utf8") : null;
  const off = () => JSON.parse(readFileSync(settingsFile, "utf8")).disabledAgentMcpServers ?? [];
  writeFileSync(agent, JSON.stringify({ mcpServers: { "walk-agent": { command: "walk-agent" } } }));
  try {
    const settings = existsSync(settingsFile) ? JSON.parse(readFileSync(settingsFile, "utf8")) : {};
    writeFileSync(settingsFile, JSON.stringify({ ...settings, disabledAgentMcpServers: ["walk-agent"] }));
    await walk.restart();
    await page.goto(`${origin}/settings/tools`);
    const on = page.getByRole("button", { name: "Turn walk-agent back on for agents in T3 Code" });
    await on.first().waitFor();
    await settle();
    await shoot("agent-server-off");
    const mark = calls.list.length;
    await on.first().click();
    await page.getByRole("button", { name: "Add walk-agent to T3 Code" }).waitFor();
    await waitUntil(() => !off().includes("walk-agent"), "the settings no longer turn it off");
    const written = calls.list.slice(mark).filter((call) => call.method === "server.updateSettings");
    assert.ok(
      written.some((call) => call.payload.patch.setAgentMcpServerOff?.name === "walk-agent"),
      `turned on by name: ${JSON.stringify(written.map((call) => call.payload))}`,
    );
    await shoot("agent-server-on");
  } finally {
    if (before === null) rmSync(agent);
    else writeFileSync(agent, before);
    await page.goto(origin);
  }
}

/** A branch made by hand in a thread's worktree is the thread's branch from then on. */
async function renamedBranch(walk) {
  const { page, sandbox, shoot } = walk;
  const folder = await inNewWorktree(walk, "Hello from a worktree that changes its branch", HELLO);
  const row = page.getByRole("navigation", { name: "Threads" }).locator('[aria-current="page"]').first();
  execFileSync("git", ["switch", "--quiet", "--create", "parity/made-by-hand"], { cwd: folder, env: sandbox.env });
  // The card of the row shows what the thread records, not what git says now.
  await row.hover();
  await page.locator("[data-slot$='popup']").filter({ hasText: "made-by-hand" }).waitFor();
  await shoot("branch-followed");
}

/** A pull request the agent opens in a turn shows on the thread as soon as the turn ends. */
async function pullRequestAfterTurn(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const git = (folder, ...args) => execFileSync("git", args, { cwd: folder, env: sandbox.env, encoding: "utf8" }).trim();
  const github = join(sandbox.dir, "github-after-turn");
  mkdirSync(github);
  const bare = join(github, "app.git");
  git(sandbox.project, "init", "-q", "--bare", bare);
  const socket = join(github, "api.sock");
  if (git(sandbox.project, "remote").includes("origin")) git(sandbox.project, "remote", "remove", "origin");
  const folder = await inNewWorktree(walk, "Hello before a pull request", HELLO);
  writeGh(sandbox.bin, github, socket);
  // Whatever host git asks for, it gets the repository above.
  writeFileSync(join(sandbox.bin, "ssh"), `#!/bin/sh\nfor last; do :; done\nexec \${last%% *} '${bare}'\n`, { mode: 0o755 });
  git(sandbox.project, "remote", "add", "origin", "git@github.com:Acme/App.git");
  git(sandbox.project, "push", "-q", "origin", "HEAD:main");
  git(sandbox.project, "remote", "set-head", "origin", "main");
  // The pull request of the branch, once the agent has opened it.
  let opened = null;
  const fake = await servePage(socket, (name, body) => {
    if (name === "PullRequestsByHead" && opened !== null) {
      const found = {};
      for (const [key, head] of Object.entries(body.variables)) {
        const alias = /^(_\d+_)head$/.exec(key)?.[1];
        const nodes = head === opened.headRefName ? [opened] : [];
        if (alias !== undefined) found[`${alias}repository`] = { pullRequests: { nodes } };
      }
      return { data: { rateLimit: { cost: 1 }, ...found } };
    }
    if (!/^GET \/repos\/acme\/app$/i.test(name)) return undefined;
    const urls = { html_url: "https://github.com/Acme/App", ssh_url: "git@github.com:Acme/App.git" };
    return { id: 1, full_name: "Acme/App", default_branch: "main", ...urls };
  });
  try {
    // Upstream asks `gh` for its socket once, as it starts.
    await walk.restart();
    await page.reload();
    await said(page, HELLO).waitFor();
    await settle();
    // The row of the pull request in the thread's panel, by its number.
    const row = page.getByText(/^#9/).first();
    assert.equal(await row.count(), 0, "no pull request yet");
    // What `git push` and `gh pr create` would have done while the agent works.
    // The branch gets no upstream, so that only asking again can find it.
    git(folder, "push", "-q", "origin", "HEAD");
    const branch = git(folder, "branch", "--show-current");
    const sha = git(folder, "rev-parse", "HEAD");
    opened = node({ number: 9, repo: "Acme/App", title: "Opened by the agent", head: branch, base: "main", sha });
    await send(page, "PARITY WRITE a file for the pull request");
    await said(page, "Wrote parity.txt.").waitFor();
    await settle();
    await row.waitFor({ timeout: 15_000 });
    await settle();
    await shoot("pull-request-after-the-turn");
  } finally {
    fake.close();
    git(sandbox.project, "remote", "remove", "origin");
  }
}

/** The panel's header counts what the whole branch changes, also once it is committed. */
async function branchTotals(walk) {
  const { page, sandbox, shoot } = walk;
  const folder = await inNewWorktree(walk, "PARITY WRITE a file", "Wrote parity.txt.");
  const git = (...args) => execFileSync("git", args, { cwd: folder, env: sandbox.env, encoding: "utf8" });
  const counted = (lines) => page.getByRole("group", { name: `${lines} additions, 0 deletions` }).first();
  await counted(1).waitFor();
  git("add", "parity.txt");
  git("commit", "--quiet", "-m", "Add a file");
  appendFileSync(join(folder, "parity.txt"), "more\n");
  git("commit", "--quiet", "--all", "-m", "Add a line");
  // The work tree is clean, and the branch is two lines ahead of its base.
  await counted(2).waitFor();
  await shoot("branch-totals");
}

const WORKTREE_TOO = /Delete the worktree too\?/;

/** Deletes the open thread from its menu in the list. */
async function deleteThread(walk) {
  const { page, settle } = walk;
  const threads = page.getByRole("navigation", { name: "Threads" });
  await threads.locator('[aria-current="page"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Delete/ }).click();
  const dialog = page.getByRole("alertdialog").filter({ hasText: /(conversation|chat) history/ });
  await dialog.getByRole("button", { name: /^(Confirm|Delete)/ }).click();
  await dialog.waitFor({ state: "hidden" });
  await settle();
}

async function answerWorktreeToo({ page, settle }, button) {
  const dialog = page.getByRole("alertdialog").filter({ hasText: WORKTREE_TOO });
  await dialog.getByRole("button", { name: button }).click();
  await dialog.waitFor({ state: "hidden" });
  await settle();
}

/**
 * The last thread of a worktree is asked whether the worktree goes with it, the
 * one before it is not. A yes takes it, but not with changes nobody has seen.
 */
async function deleteWithWorktree(walk) {
  const { page, sandbox, settle, shoot, isUpstream } = walk;
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, env: sandbox.env, encoding: "utf8" }).trim();
  const question = page.getByRole("alertdialog").filter({ hasText: WORKTREE_TOO });
  const folder = await inNewWorktree(walk, "Hello from the first of two in a worktree", HELLO);
  const first = page.url();
  const branch = git(folder, "branch", "--show-current");
  await newThread(walk);
  await LOOKS[walk.look].openBranches(page);
  await page.getByPlaceholder(/^Search refs/).fill(branch);
  await settle();
  await page.getByRole("option", { name: branch }).first().click();
  await send(page, "PARITY WRITE a file beside the first");
  await said(page, "Wrote parity.txt.").waitFor();
  await settle();
  assert.ok(existsSync(join(folder, "parity.txt")), "both threads work in the worktree");
  rmSync(join(folder, "parity.txt"));

  await deleteThread(walk);
  assert.equal(await question.count(), 0, "no question while another thread uses the worktree");
  assert.ok(existsSync(join(folder, "README.md")), "the worktree is still there");

  await page.goto(first);
  await said(page, HELLO).waitFor();
  await settle();
  // Pushed nowhere: the branch keeps it.
  git(folder, "commit", "-q", "--allow-empty", "-m", "Only on the branch");
  const commit = git(folder, "rev-parse", "HEAD");
  await deleteThread(walk);
  await question.waitFor();
  await shoot("delete-the-worktree-too");
  await answerWorktreeToo(walk, /^(Confirm|Delete)/);
  await shoot("worktree-deleted");
  // The server removes it after the dialog has closed.
  await waitUntil(() => !existsSync(folder), "the worktree is gone", A_LATER_LOOK);
  assert.ok(!git(sandbox.project, "worktree", "list").includes(folder), "for git too");
  assert.equal(git(sandbox.project, "rev-parse", `refs/heads/${branch}`), commit, "the branch and its commit stay");

  const kept = await inNewWorktree(walk, "Hello from a worktree that stays", HELLO);
  await deleteThread(walk);
  await answerWorktreeToo(walk, "Cancel");
  assert.ok(existsSync(join(kept, "README.md")), "a no keeps the worktree");

  const changed = await inNewWorktree(walk, "PARITY WRITE a file nobody has committed", "Wrote parity.txt.");
  await deleteThread(walk);
  // Upstream removes it with the file.
  if (isUpstream) return answerWorktreeToo(walk, /^(Confirm|Delete)/);
  // Looked for at once: the message goes away by itself, on a slow machine before the app has settled.
  await question.getByRole("button", { name: /^(Confirm|Delete)/ }).click();
  await page.getByText("Failed to delete worktree", { exact: true }).waitFor();
  await page.getByText(/Could not remove \S+ The worktree has changes that are not committed/).waitFor();
  await shoot("worktree-kept-with-its-changes");
  await settle();
  assert.equal(readFileSync(join(changed, "parity.txt"), "utf8"), "parity\n", "the agent's file is still there");
}

/**
 * Nothing is cleaned up until a rule is on. Then what deleted threads left goes,
 * but not with changes nobody has seen, and the page says why.
 */
async function storageCleanup(walk) {
  const { page, settle, shoot } = walk;
  const isGone = (folder) => () => !existsSync(folder);
  const inUse = await inNewWorktree(walk, "Hello from a worktree in use", HELLO);
  const itsThread = page.url();
  const left = await inNewWorktree(walk, "Hello from a worktree to be left", HELLO);
  await deleteThread(walk);
  await answerWorktreeToo(walk, "Cancel");
  const changed = await inNewWorktree(walk, "PARITY WRITE a file and leave it", "Wrote parity.txt.");
  await deleteThread(walk);
  await answerWorktreeToo(walk, "Cancel");

  await openSettings(walk, "Maintenance");
  const deleteNow = page.getByRole("button", { name: "Delete now", exact: true });
  await deleteNow.waitFor();
  await settle();
  assert.ok(await deleteNow.isDisabled(), "nothing to do without a rule");
  assert.ok(existsSync(left), "no rule is on at first");
  await shoot("cleanup-without-rules");
  const to = (name) => page.getByRole("button", { name, exact: true }).click();
  await to("Worktrees");
  const rule = page.getByRole("switch", { name: "Delete worktrees with deleted threads" });
  await rule.click();
  await waitUntil(isGone(left), "the worktree of a deleted thread to go by itself", A_LATER_LOOK);
  await settle();
  await shoot("cleanup-rule");
  await to("Maintenance");
  await deleteNow.click();
  await settle(800);
  await page.getByRole("button", { name: /^Last run/ }).click();
  // The step before may have left one too: in a walk of all steps, unlike in a part of it.
  await page.getByText(/^Has uncommitted changes/).first().waitFor();
  await page.getByText(changed, { exact: true }).scrollIntoViewIfNeeded();
  await settle();
  await shoot("cleanup-kept");
  assert.equal(readFileSync(join(changed, "parity.txt"), "utf8"), "parity\n", "the agent's file is still there");

  rmSync(join(changed, "parity.txt"));
  await deleteNow.click();
  await waitUntil(isGone(changed), "the folder to go without the file", A_LATER_LOOK);
  await settle();
  assert.ok(existsSync(join(inUse, "README.md")), "the one in use stays");
  // The rule also runs by itself. If it did just before or after the click, the last run removed nothing.
  const why = page.getByText("Thread was deleted", { exact: true }).first();
  if (await why.count()) await why.scrollIntoViewIfNeeded();
  await shoot("cleanup-removed");
  await page.getByRole("button", { name: "Close", exact: true }).click();

  await page.goto(itsThread);
  await said(page, HELLO).waitFor();
  await settle();
  await deleteThread(walk);
  const question = page.getByRole("alertdialog").filter({ hasText: WORKTREE_TOO });
  if (await question.count()) await answerWorktreeToo(walk, "Cancel");
  await waitUntil(isGone(inUse), "the worktree to go after its thread, without being asked for", A_LATER_LOOK);

  await openSettings(walk, "Worktrees");
  await rule.click();
  await settle();
  // The page behind it has no thread any more.
  await page.getByRole("button", { name: "Close", exact: true }).click();
  await settle();
}

/** What is not committed after a turn, down to the line. */
async function review(walk) {
  const { page, sandbox, settle, shoot } = walk;
  rmSync(join(sandbox.project, "parity.txt"), { force: true });
  await newThread(walk);
  await send(page, "PARITY WRITE a file");
  await said(page, "Wrote parity.txt.").waitFor();
  await page.getByRole("button", { name: /^Changes .*1 additions, 0 deletions/ }).click();
  const panel = page.getByRole("region", { name: /^Workspace panel/ });
  await panel.getByRole("button", { name: "Expand parity.txt" }).click();
  await panel.getByText(/^\s*parity\s*$/).first().waitFor();
  await settle(800);
  await shoot("review");
  await LOOKS[walk.look].closePanel(page);
  await remember(walk, "review");
}

/** A changed file that is not UTF-8 reads as what it says, not as replacement characters. */
async function legacyEncoding(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const file = join(sandbox.project, "legacy.txt");
  // "中文内容" in GB18030.
  writeFileSync(file, Buffer.from("d6d0cec4c4dac8dd0a", "hex"));
  rmSync(join(sandbox.project, "parity.txt"), { force: true });
  await newThread(walk);
  await send(page, "PARITY WRITE a file");
  await said(page, "Wrote parity.txt.").waitFor();
  await page.getByRole("button", { name: /^Changes / }).click();
  const panel = page.getByRole("region", { name: /^Workspace panel/ });
  await panel.getByRole("button", { name: "Expand legacy.txt" }).click();
  await panel.getByText("中文内容").first().waitFor();
  await settle(800);
  await shoot("legacy-encoding");
  await LOOKS[walk.look].closePanel(page);
  rmSync(file);
}

/** What the agent wrote is committed from the git menu, with a typed message. */
async function commit(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  rmSync(join(sandbox.project, "parity.txt"), { force: true });
  await newThread(walk);
  await send(page, "PARITY WRITE a file");
  await said(page, "Wrote parity.txt.").waitFor();
  await settle();
  // The card shows the git actions only once asked to.
  await page.getByRole("button", { name: /^Changes / }).click({ button: "right" });
  await page.getByRole("menuitemcheckbox", { name: "Git actions" }).click();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Git action options" }).click();
  await page.getByRole("menuitem", { name: "Commit", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Commit changes" });
  await dialog.getByRole("textbox").fill("Committed by the walk");
  await shoot("commit-dialog");
  await dialog.getByRole("button", { name: "Commit", exact: true }).click();
  await LOOKS[walk.look].committed(page);
  await waitUntil(() => git("status", "--porcelain") === "", "the commit");
  await shoot("committed");
  assert.equal(git("log", "-1", "--format=%s"), "Committed by the walk\n", "the commit");
  assert.equal(git("status", "--porcelain"), "", "nothing is left");

  // The one-click button: a model writes the message.
  const remote = join(sandbox.dir, "remote.git");
  git("init", "-q", "--bare", remote);
  git("remote", "add", "origin", remote);
  git("push", "-q", "-u", "origin", "HEAD");
  writeFileSync(join(sandbox.project, "parity.txt"), "parity\nmore\n");
  // The end of a turn has the app look at the checkout again.
  await send(page, "Changed");
  await said(page, "Changed").waitFor();
  await LOOKS[walk.look].commitAndPush(page);
  await page.getByRole("button", { name: "Commit & push to main" }).click();
  await LOOKS[walk.look].pushed(page);
  await waitUntil(
    () => git("status", "--porcelain") === "" && git("rev-parse", "origin/main") === git("rev-parse", "HEAD"),
    "the push",
  );
  await shoot("committed-with-a-written-message");
  assert.equal(git("log", "-1", "--format=%B").trim(), "Parity subject\n\nParity body", "the written message");
  assert.equal(git("rev-parse", "origin/main"), git("rev-parse", "HEAD"), "pushed");
  assert.equal(git("status", "--porcelain"), "", "nothing is left again");
}

/**
 * The rows of the last 40 turns. A page shows no more than the last 50 of a long
 * thread, and how it shows the oldest is up to what the browser kept of the
 * thread and when: with or without the first message and the work of a turn.
 */
function lastTurns(rows) {
  const starts = rows.flatMap((line, at) => (line === "You" ? [at] : []));
  return rows.slice(starts.at(-40) ?? 0);
}

/** The threads of the steps before are the same after another restart, and go on. */
async function restartAgain(walk) {
  const { page, settle, shoot, kept } = walk;
  // Named alone, or in a part of the walk, no step before may have left one.
  if (kept.length === 0) {
    await newThread(walk);
    await send(page, "Are you there?");
    await said(page, HELLO).waitFor();
    await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
    await settle();
    await remember(walk, "its-own");
  }
  await walk.restart();
  for (const { name, address, rows } of kept) {
    await page.goto(address);
    await page.locator("[data-timeline-row-id]").first().waitFor();
    await settle();
    assert.deepEqual(lastTurns(await conversation(page)), lastTurns(rows), `the thread of "${name}" after the restart`);
    await send(page, "Still there?");
    await said(page, "Still there?").waitFor();
    await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
    await said(page, HELLO).waitFor();
    await settle();
    await shoot(`${name}-after-restart`);
  }
}

/**
 * The agent hands `task` to a child thread with the server's own tool and is
 * woken by its result. The child is no thread of the list: it is found under
 * its parent, in the panel of the thread's lineage, and opens from there.
 */
async function handOver(walk, word, task, picture) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, `PARITY ${word} ${task}`);
  await said(page, "The task is with another thread.").waitFor({ timeout: 30_000 });
  await said(page, /came back with: Wrote parity\.txt\./).waitFor({ timeout: 30_000 });
  await settle();
  const threads = page.getByRole("navigation", { name: "Threads" });
  assert.equal(await threads.getByText(task).count(), 0, "the child has no row of its own");
  await LOOKS[walk.look].openLineage(page);
  const child = page.getByRole("region", { name: "Lineage" }).getByRole("button", { name: new RegExp(`^${task} `) });
  await child.waitFor();
  await shoot(`${picture}-under-its-parent`);
  // It opens beside its parent, which stays where it is.
  await child.click();
  const panel = page.getByRole("region", { name: /^Workspace panel/ });
  await panel.getByRole("region", { name: "Conversation" }).getByText("Wrote parity.txt.").waitFor();
  // Its name, and the task as the parent sent it.
  await panel.getByRole("heading", { name: task, exact: true }).waitFor();
  await panel.getByRole("region", { name: "Conversation" }).getByText(task, { exact: true }).waitFor();
  await settle();
  await shoot(`${picture}-child`);
  await LOOKS[walk.look].closePanel(page);
}

/** A task handed over: the child works in the parent's folder. */
async function delegate(walk) {
  const { sandbox } = walk;
  rmSync(join(sandbox.project, "parity.txt"), { force: true });
  await handOver(walk, "DELEGATE", "PARITY WRITE a file", "delegated");
  assert.equal(readFileSync(join(sandbox.project, "parity.txt"), "utf8"), "parity\n", "the child works in the project");
  await remember(walk, "delegate");
}

/** The same, and the child gets a worktree of its own. */
async function branchOff(walk) {
  const { sandbox } = walk;
  rmSync(join(sandbox.project, "parity.txt"), { force: true });
  const before = worktrees(walk);
  await handOver(walk, "BRANCH", "PARITY WRITE a file elsewhere", "branched");
  const made = worktrees(walk).filter((folder) => !before.includes(folder));
  assert.equal(made.length, 1, "one worktree more");
  assert.equal(readFileSync(join(made[0], "parity.txt"), "utf8"), "parity\n", "the child works in the worktree");
  assert.ok(!existsSync(join(sandbox.project, "parity.txt")), "the project's own folder is untouched");
  await remember(walk, "branched");
}

/** The composer's menu of agents and models, whichever it shows now. */
async function modelMenu(page) {
  const picker = page.getByRole("dialog", { name: "Choose model" });
  // A draft that is drawn anew just after it opened closes the menu again.
  await waitUntil(async () => {
    if (!(await picker.isVisible())) await page.locator("[data-chat-provider-model-picker]").last().click();
    await delay(750);
    return picker.isVisible();
  }, "the model menu stays open");
  return picker;
}

/** Codex and its first model, for a new thread. */
async function pickCodex({ page, shoot }) {
  const picker = await modelMenu(page);
  await picker.getByRole("button", { name: "Codex", exact: true }).click();
  await shoot("codex-models");
  await picker.getByRole("option", { name: /^GPT Parity(?! Mini)/ }).first().click();
  await page.keyboard.press("Escape");
  await picker.waitFor({ state: "hidden" });
}

/**
 * Codex runs a command, takes a message into its turn, is stopped, answers
 * after that and after a restart, and asks before a command.
 */
async function codex(walk) {
  const { page, sandbox, settle, shoot } = walk;
  await followUp(walk, "Steer");
  addCodex(sandbox);
  await walk.restart();
  await page.reload();
  await settle();
  await newThread(walk);
  await pickCodex(walk);

  await send(page, "PARITY RUN a command");
  await said(page, "The command printed parity.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("codex-command");
  await send(page, "PARITY ITEMS of all kinds");
  await said(page, "Everything is done.").waitFor();
  await settle();
  await shoot("codex-items");

  await send(page, "PARITY STEER me");
  await said(page, "Waiting for more.").waitFor();
  await composer(page).click();
  await composer(page).pressSequentially("and be quick");
  await page.getByRole("button", { name: "Steer message" }).click();
  await said(page, "You added: and be quick").waitFor();

  await send(page, "PARITY HOLD please");
  await said(page, "Holding until interrupted.").waitFor();
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();
  await shoot("codex-stopped");
  await send(page, "PARITY hello again");
  await said(page, "Parity says hello again.").waitFor();

  const address = page.url();
  await walk.restart();
  await page.goto(address);
  await said(page, "Parity says hello again.").waitFor();
  await send(page, "PARITY good morning");
  await said(page, "Parity says good morning.").waitFor({ timeout: 30_000 });

  await newThread(walk);
  await pickCodex(walk);
  await choose(walk, "Supervised");
  await send(page, "PARITY ASK first");
  const approve = page.getByRole("button", { name: /^(Approve|Allow)/ }).first();
  await approve.waitFor();
  await settle(800);
  await shoot("codex-permission");
  await approve.click();
  await said(page, "The answer was accept.").waitFor();
  await settle();
  await shoot("codex-answered");
}

/** Codex forgets a message that is taken back, and a fork knows what was said up to it. */
async function codexUndo(walk) {
  const { page, sandbox, settle, shoot } = walk;
  addCodex(sandbox);
  await walk.restart();
  await page.reload();
  await settle();
  const say = async (text, answer) => {
    await send(page, text);
    await said(page, answer).waitFor({ timeout: 30_000 });
    await settle();
  };
  await newThread(walk);
  await pickCodex(walk);
  await say("PARITY PLUM. The password is PLUM", "Parity says PLUM.");
  await say("PARITY FIG. The password is FIG", "Parity says FIG.");
  await page.getByRole("button", { name: "Edit from here" }).last().click();
  const dialog = page.getByRole("alertdialog", { name: "Edit from here?" });
  await dialog.waitFor();
  await dialog.getByRole("button", { name: "Revert and keep changes" }).click();
  await dialog.waitFor({ state: "hidden" });
  await settle();
  assert.match(await composer(page).innerText(), /The password is FIG/, "the prompt is back in the composer");
  await empty(page);
  await say("PARITY RECALL", "I recall PLUM.");
  await shoot("codex-undone");

  await say("PARITY KIWI. The password is KIWI", "Parity says KIWI.");
  const source = page.url();
  await said(page, "Parity says PLUM.").hover();
  await page.getByRole("button", { name: "Fork from this response" }).first().click();
  await page.waitForURL((url) => url.href !== source);
  await said(page, "Forked from conversation").waitFor();
  await settle();
  await say("PARITY LIME. The password is LIME", "Parity says LIME.");
  await say("PARITY RECALL", "I recall PLUM and LIME.");
  await shoot("codex-forked");
}

/** An MCP server asks through Codex, and Codex asks in a message without waiting for the answer. */
async function codexQuestions(walk) {
  const { page, sandbox, settle, shoot } = walk;
  addCodex(sandbox);
  await walk.restart();
  await page.reload();
  await settle();
  await newThread(walk);
  await pickCodex(walk);
  await choose(walk, "Supervised");
  const told = page.getByRole("region", { name: "Conversation" }).getByText('The answer was {"action":"accept"');
  await send(page, "PARITY FORM please");
  const approve = page.getByRole("button", { name: "Approve", exact: true });
  await approve.waitFor({ timeout: 30_000 });
  await page.getByText("May I keep a note?").first().waitFor();
  await settle(800);
  await shoot("codex-form");
  await approve.click();
  await told.first().waitFor();
  await settle();

  await send(page, "PARITY TOOL please");
  await page.getByRole("button", { name: "More approval options" }).click();
  await shoot("codex-tool");
  await page.getByRole("menuitem", { name: "Always allow in this project" }).click();
  await told.nth(1).waitFor();
  await settle();
  // The project remembers it, also after a restart.
  const address = page.url();
  await walk.restart();
  await page.goto(address);
  await settle();
  await send(page, "PARITY TOOL again");
  await told.nth(2).waitFor({ timeout: 30_000 });
  await settle();

  await send(page, "PARITY LATER please");
  await said(page, "I go on meanwhile.").waitFor();
  await page.getByText("Which color?").first().waitFor();
  await settle(800);
  await shoot("codex-question");
  await LOOKS[walk.look].offered(page, "Blue").click();
  await page.getByText("Anything else?").last().waitFor();
  await composer(page).click();
  await composer(page).pressSequentially("No, thanks");
  await LOOKS[walk.look].submitAnswers(page);
  await said(page, "No, thanks").waitFor();
  await settle();
  await shoot("codex-question-answered");
}

/** The context of a thread of Codex is made shorter, with the command its list offers. */
async function codexCompact(walk) {
  const { page, sandbox, settle, shoot } = walk;
  addCodex(sandbox);
  await walk.restart();
  await page.reload();
  await settle();
  await newThread(walk);
  await pickCodex(walk);
  await send(page, "PARITY hello");
  await said(page, "Parity says hello.").waitFor({ timeout: 30_000 });
  await settle();
  await composer(page).click();
  await composer(page).pressSequentially("/comp");
  await page.getByRole("option", { name: /compact/ }).first().waitFor();
  await shoot("codex-commands");
  await empty(page);
  await send(page, "/compact");
  await said(page, LOOKS[walk.look].compacted).waitFor();
  await settle();
  await shoot("codex-compacted");
}

/** A subagent of Codex asks the person, and has a thread of its own beside the conversation. */
async function codexSubagents(walk) {
  const { page, sandbox, settle, shoot } = walk;
  addCodex(sandbox);
  await walk.restart();
  await page.reload();
  await settle();
  await newThread(walk);
  await pickCodex(walk);
  await send(page, "PARITY SPAWN please");
  await said(page, "The subagent says child.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("codex-subagent");
  await LOOKS[walk.look].openLineage(page);
  await page.getByRole("button", { name: /Look the word up/ }).first().click();
  const pane = page.getByTestId("side-thread-pane");
  await pane.getByText("The word is child.").waitFor();
  await settle();
  await shoot("codex-subagent-thread");
}

/** OpenCode is turned on, says what it found, and offers its models. */
async function openCode(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  addAgent(sandbox, "opencode");
  const file = join(sandbox.base, "userdata", "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.providerInstances = {
    ...settings.providerInstances,
    opencode: { driver: "opencode", enabled: true, config: {} },
  };
  writeFileSync(file, JSON.stringify(settings));
  await walk.restart();
  await page.goto(`${origin}/settings/providers`);
  await LOOKS[walk.look].chooseProvider(page, "OpenCode");
  // The redesigned page says it without the label.
  await page.getByText(/^Authenticated( · opencode)?|Authenticated Limited support/).first().waitFor({ timeout: 30_000 });
  await settle();
  await shoot("opencode-settings");
  await page.goto(origin);
  await newThread(walk);
  const picker = await modelMenu(page);
  await picker.getByRole("button", { name: "OpenCode", exact: true }).click();
  await picker.getByRole("option", { name: /^Claude Parity(?! Old)/ }).first().waitFor();
  await shoot("opencode-models");
  await picker.getByRole("option", { name: /^Claude Parity(?! Old)/ }).first().click();
  // The menu stays open for the options of the model.
  await page.keyboard.press("Escape");
  await picker.waitFor({ state: "hidden" });

  await send(page, "PARITY RUN a command");
  await said(page, "The command printed parity.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("opencode-command");
  await send(page, "PARITY HOLD please");
  await said(page, "Holding until interrupted.").waitFor();
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();
  await shoot("opencode-stopped");

  const address = page.url();
  await walk.restart();
  await page.goto(address);
  await said(page, "The command printed parity.").waitFor();
  await send(page, "PARITY good morning");
  await said(page, "Parity says good morning.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("opencode-after-restart");

  // A subagent's session is given the thread's rules.
  await send(page, "PARITY TASK for a helper");
  await said(page, "The helper is done.").waitFor({ timeout: 30_000 });
  const rules = readFileSync(join(sandbox.dir, "opencode.log"), "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .filter((entry) => entry.method === "PATCH")
    .map((entry) => entry.body.permission)
    .filter((list) => list?.some((rule) => rule.permission === "t3code/child-rules"));
  const bash = (list) => list.findLast((rule) => rule.permission === "bash" || rule.permission === "*").action;
  assert.deepEqual(rules.map(bash), ["allow"], "what the helper may run");

  // The subagent has a thread of its own beside the conversation.
  await LOOKS[walk.look].openLineage(page);
  await page.getByRole("button", { name: /Look/ }).first().click();
  const pane = page.getByTestId("side-thread-pane");
  await pane.getByText("The helper looked.").waitFor();
  await settle();
  await shoot("opencode-subagent-thread");
  await page.goto(address);

  // What OpenCode does by itself once a background task ends is a turn too.
  await send(page, "PARITY BACKGROUND task");
  await said(page, "The helper works in the background.").waitFor({ timeout: 30_000 });
  await settle();
  writeFileSync(join(sandbox.dir, "opencode.wake"), "");
  await said(page, "The background task returned CHILD_OK.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("opencode-background");
}

/** Pi is turned on, says what it found, runs, asks, is stopped and resumes. */
async function pi(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  addAgent(sandbox, "pi");
  const file = join(sandbox.base, "userdata", "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.providerInstances = {
    ...settings.providerInstances,
    pi: { driver: "pi", enabled: true, config: {} },
  };
  writeFileSync(file, JSON.stringify(settings));
  await walk.restart();
  await page.goto(`${origin}/settings/providers`);
  await LOOKS[walk.look].chooseProvider(page, "Pi");
  // The redesigned page says it without the label.
  await page.getByText(/^Authenticated( · pi)?|Authenticated Limited support/).first().waitFor({ timeout: 30_000 });
  await settle();
  await shoot("pi-settings");
  await page.goto(origin);
  await composer(page).waitFor();
  await settle();
  // The draft is drawn anew when the providers arrive, which closes an open menu: once more then.
  const twice = (act) => act().catch(act);
  await twice(() => newThread(walk));
  await twice(async () => {
    const picker = await modelMenu(page);
    await picker.getByRole("button", { name: "Pi", exact: true }).click();
    await picker.getByRole("option", { name: /^Claude Parity/ }).first().waitFor();
    await shoot("pi-models");
    await picker.getByRole("option", { name: /^Claude Parity/ }).first().click();
    // The menu stays open for the options of the model.
    await page.keyboard.press("Escape");
    await picker.waitFor({ state: "hidden" });
  });
  // Chosen in the draft: an open thread does not show it in every look.
  await choose(walk, "Supervised");

  await send(page, "PARITY RUN a command");
  await said(page, "The command printed parity.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("pi-command");
  await send(page, "PARITY HOLD please");
  await said(page, "Holding until interrupted.").waitFor();
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();
  await shoot("pi-stopped");

  const address = page.url();
  await walk.restart();
  await page.goto(address);
  await said(page, "The command printed parity.").waitFor();
  await send(page, "PARITY good morning");
  await said(page, "Reply to: PARITY good morning").waitFor({ timeout: 30_000 });
  await send(page, "PARITY ASK first");
  const approve = page.getByRole("button", { name: /^(Approve|Allow)/ }).first();
  await approve.waitFor({ timeout: 30_000 });
  await settle(800);
  await shoot("pi-permission");
  await approve.click();
  await said(page, "The command was allowed.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("pi-answered");
}

/** Muse Code is turned on, says what it found, runs, asks, is stopped and resumes. */
async function muse(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  addAgent(sandbox, "muse");
  const file = join(sandbox.base, "userdata", "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.providerInstances = {
    ...settings.providerInstances,
    muse: { driver: "muse", enabled: true, config: {} },
  };
  writeFileSync(file, JSON.stringify(settings));
  await walk.restart();
  await page.goto(`${origin}/settings/providers`);
  await LOOKS[walk.look].chooseProvider(page, "Muse Code");
  await page.getByText(/1\.4\.4-R2/).first().waitFor({ timeout: 30_000 });
  await settle();
  await shoot("muse-settings");
  await page.goto(origin);
  await composer(page).waitFor();
  await settle();
  // The draft is drawn anew when the providers arrive, which closes an open menu: once more then.
  const twice = (act) => act().catch(act);
  await twice(() => newThread(walk));
  await twice(async () => {
    const picker = await modelMenu(page);
    await picker.getByRole("button", { name: "Muse Code", exact: true }).click();
    await picker.getByRole("option", { name: /^Muse Parity 1/ }).first().waitFor();
    await shoot("muse-models");
    await picker.getByRole("option", { name: /^Muse Parity 1/ }).first().click();
    // The menu stays open for the options of the model.
    await page.keyboard.press("Escape");
    await picker.waitFor({ state: "hidden" });
  });
  // Chosen in the draft: an open thread does not show it in every look.
  await choose(walk, "Supervised");

  await send(page, "PARITY RUN a command");
  await said(page, "The command printed parity.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("muse-command");
  await send(page, "PARITY HOLD please");
  await said(page, "Holding until interrupted.").waitFor();
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();
  await shoot("muse-stopped");
  await send(page, "PARITY FAIL now");
  await said(page, "The model is overloaded.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("muse-failed");

  const address = page.url();
  await walk.restart();
  await page.goto(address);
  await said(page, "The command printed parity.").waitFor();
  await send(page, "PARITY good morning");
  await said(page, "Reply to: PARITY good morning").waitFor({ timeout: 30_000 });
  await send(page, "PARITY ASK first");
  // Once: the redesigned page lists the answer for the session first, and asks again about it.
  const approve = page.getByRole("button", { name: /^(Allow once|Approve once|Approve)$/ }).first();
  await approve.waitFor({ timeout: 30_000 });
  await settle(800);
  await shoot("muse-permission");
  await approve.click();
  await said(page, "The command was allowed.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("muse-allowed");
}

/** A second Claude account beside the default one: the same program, another config folder. */
async function addAccount(walk) {
  const { page, sandbox, settle } = walk;
  const file = join(sandbox.base, "userdata", "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.providerInstances = {
    ...settings.providerInstances,
    claude_other: {
      driver: "claudeAgent",
      enabled: true,
      displayName: "Claude (other)",
      config: { homePath: join(sandbox.dir, "claude-other") },
    },
  };
  writeFileSync(file, JSON.stringify(settings));
  await walk.restart();
  await page.reload();
  await settle();
}

/** Moves the open thread or draft to the account of that name, with that model. */
async function pickAccount({ page }, account, model = /^Claude Opus 5\.5/) {
  const picker = await modelMenu(page);
  const accounts = picker.getByRole("button", { name: account, exact: true });
  const models = picker.getByRole("option", { name: model }).first();
  await models.or(accounts).first().waitFor();
  // With one account the menu has no list of them.
  if (await accounts.isVisible()) await accounts.click();
  await models.click();
  // The menu stays open for the options of the model.
  await page.keyboard.press("Escape");
  await picker.waitFor({ state: "hidden" });
}

/**
 * A thread moves to another Claude account and back. Each account is told what
 * it has missed, and the first one still has what it was told itself.
 */
async function otherAccount(walk) {
  const { page, settle, shoot } = walk;
  await addAccount(walk);
  await newThread(walk);
  const say = async (text, answer) => {
    await send(page, text);
    await said(page, answer).waitFor({ timeout: 30_000 });
    await settle();
  };
  await say("The password is PLUM", HELLO);

  await pickAccount(walk, "Claude (other)");
  await say("PARITY RECALL", "In claude-other I recall PLUM.");
  await shoot("other-account");
  await say("The password is FIG", HELLO);
  await say("PARITY RECALL", "In claude-other I recall PLUM and FIG.");

  await pickAccount(walk, "Claude");
  await say("PARITY RECALL", "In .claude I recall PLUM and FIG.");
  await shoot("first-account-again");
  await remember(walk, "account");
}

/**
 * Another login for Claude from the settings: given up, with a code from the
 * page, signed out, and with a browser that comes back by itself. Ends signed
 * in, as the steps after it need.
 */
async function claudeLogin(walk) {
  try {
    await signInAndOut(walk);
  } catch (error) {
    // The steps after need Claude signed in; else each of them fails too.
    const home = join(walk.sandbox.home, ".claude");
    rmSync(join(home, ".parity-no-display"), { force: true });
    writeFileSync(join(home, ".parity-login"), "parity@localhost");
    await walk.restart();
    throw error;
  }
}

async function signInAndOut(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const noDisplay = join(sandbox.home, ".claude", ".parity-no-display");
  mkdirSync(dirname(noDisplay), { recursive: true });
  writeFileSync(noDisplay, "");
  await page.goto(`${origin}/settings/providers`);
  const look = LOOKS[walk.look];
  await look.chooseProvider(page, "Claude");
  const setup = accountRow(page);
  const signIn = look.signInPart(page);
  const button = (name) => setup.getByRole("button", { name, exact: true });
  const inSignIn = (name) => signIn.getByRole("button", { name, exact: true });
  const signedInAs = async (email) => {
    await setup.getByText("Signed in as").waitFor({ timeout: 30_000 });
    // The list of providers follows a moment later, and another address is hidden again.
    await settle();
    await button("Toggle account email visibility").click();
    await setup.getByText(email).waitFor();
  };
  await signedInAs("parity@localhost");

  await look.startSignIn(page, "Change account");
  // The redesigned app says so in its dialog and in the row behind it.
  await page.getByText("Finish signing in in your browser.").first().waitFor();
  await inSignIn("Cancel sign-in").click();
  // Its dialog closes with the sign-in; upstream's app has none.
  await page.getByRole("dialog", { name: /^Sign in to / }).waitFor({ state: "hidden" });
  await button("Change account").waitFor();

  await look.startSignIn(page, "Change account", "Anthropic Console");
  await page.getByLabel("Paste the code").fill("two words");
  await inSignIn("Continue").click();
  await page.getByText("Paste the code that claude.ai shows, then try again.").waitFor();
  await shoot("claude-login-code");
  await page.getByLabel("Paste the code").fill("bad-ada");
  await inSignIn("Continue").click();
  await page.getByText("Claude Code could not finish sign-in. Start sign-in again.").waitFor();
  await look.startSignIn(page, "Change account");
  await page.getByLabel("Paste the code").fill("good-ada");
  await inSignIn("Continue").click();
  await look.signedIn(page);
  await signedInAs("ada@localhost");
  await shoot("claude-login-changed");

  await button("Sign out").click();
  await page.getByText("This stops running threads that share this sign-in.").waitFor();
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await button("Sign in").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("claude-login-signed-out");

  rmSync(noDisplay);
  await look.startSignIn(page, "Sign in");
  await inSignIn("Open browser").waitFor();
  assert.equal(await page.getByLabel("Paste the code").count(), 0, "the browser comes back by itself");
  await shoot("claude-login-browser");
  writeFileSync(`${sandbox.claudeLog}.go`, "");
  await look.signedIn(page);
  await signedInAs("browser@localhost");
  await page.goto(origin);
  await settle();
}

/**
 * Codex accounts from the settings: the first signs in with a key that is
 * refused and one that is taken, in the browser and out again. The browser runs
 * on the server's machine, so no code for another device is asked for.
 */
async function codexLogin(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const look = LOOKS[walk.look];
  addCodex(sandbox);
  await walk.restart();
  await page.goto(`${origin}/settings/providers`);
  await look.chooseProvider(page, "Codex");
  const setup = accountRow(page);
  const signIn = look.signInPart(page);
  const button = (part, name) => part.getByRole("button", { name, exact: true });
  const inTheBrowser = async () => {
    await button(signIn, "Open browser").waitFor();
    writeFileSync(`${sandbox.codexLog}.login`, "ok");
    await look.signedIn(page);
  };
  await look.startSignIn(page, "Change account", "API key");
  await page.getByLabel("OpenAI API key").fill("bad-key");
  await shoot("codex-login-key");
  await button(signIn, "Connect").click();
  await page.getByText("Codex did not accept the API key.").waitFor();
  await look.startSignIn(page, "Change account");
  await page.getByLabel("OpenAI API key").fill("good-key");
  await button(signIn, "Connect").click();
  await look.signedIn(page);
  await setup.getByText("Signed in.", { exact: true }).waitFor({ timeout: 30_000 });

  await look.startSignIn(page, "Change account", "ChatGPT account");
  await button(signIn, "Open browser").waitFor();
  await shoot("codex-login-browser");
  await inTheBrowser();
  await setup.getByText("Signed in as").waitFor({ timeout: 30_000 });
  await settle();
  await button(setup, "Toggle account email visibility").click();
  await setup.getByText("browser@localhost").waitFor();
  await shoot("codex-login-changed");

  await button(setup, "Sign out").click();
  await page.getByText("This stops running threads that share this sign-in.").waitFor();
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await button(setup, "Sign in").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("codex-login-signed-out");
  await look.startSignIn(page, "Sign in");
  await button(signIn, "Open browser").waitFor();
  await button(signIn, "Cancel sign-in").click();
  await button(setup, "Retry sign-in").waitFor();
  await look.startSignIn(page, "Retry sign-in");
  await inTheBrowser();
  await setup.getByText("Signed in as").waitFor({ timeout: 30_000 });
  await page.goto(origin);
  await settle();
}

/**
 * A ChatGPT account whose login the server keeps, on a machine that has no
 * `codex`: it is added, the server downloads a Codex of its own, the person
 * signs in, and a thread is answered. A newer release comes out, and the
 * account's page updates to it. The releases and OpenAI are servers on this
 * machine.
 */
async function keptChatGptAccount(walk) {
  const releases = await codexReleases();
  const openai = await openAi({
    email: "chatgpt@localhost",
    model: { slug: "gpt-parity", display_name: "GPT Parity" },
  });
  try {
    const its = await walk.another("chatgpt", {
      env: {
        TALIA_CODEX_RELEASES: releases.base,
        TALIA_CODEX_PIN: releases.pin,
        TALIA_CHATGPT_SIGN_IN: openai.base,
        // With update checks on, neither Claude's model list nor npm is asked.
        TALIA_MODEL_MANIFEST_URL: "",
      },
      settings: { enableProviderUpdateChecks: true },
      prepare: ({ bin }) => writeFileSync(join(bin, "npm"), "#!/bin/sh\nexit 1\n", { mode: 0o755 }),
    });
    const page = await walk.open(undefined, its.origin);
    const mine = { ...walk, page, origin: its.origin, token: its.token, sandbox: its.sandbox };
    mine.shoot = (name) => walk.shoot(name, page);
    const { settle, shoot } = mine;
    await signIn(mine);
    await addProject(mine);
    // The sign-in page and the address it sends the browser back to are not the app's.
    await page.context().route(`${openai.base}**`, (route) => route.continue());
    await page.context().route(/^http:\/\/127\.0\.0\.1:\d+\/auth\/callback/, (route) => route.continue());

    await page.goto(`${its.origin}/settings/providers`);
    await page.getByRole("button", { name: "Add provider" }).first().click();
    await settle();
    await shoot("kept-account-form");
    await page.getByRole("button", { name: "Connect a ChatGPT account instead" }).click();
    // The app sets the account up by itself: it has Codex downloaded, opens
    // OpenAI's page, and says when the sign-in there is done.
    const popup = page.waitForEvent("popup", { timeout: 60_000 });
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    const opened = await popup;
    await page.getByText("Your ChatGPT plan is connected").waitFor({ timeout: 60_000 });
    await opened.close();
    await settle();
    await shoot("kept-account-signed-in");
    await page.getByRole("button", { name: "Continue", exact: true }).click();
    const own = join(its.sandbox.base, "tools", "codex", releases.version, "bin", "codex");
    assert.ok(existsSync(own), "the server downloaded its own Codex");

    await page.goto(its.origin);
    await newThread(mine);
    await pickAccount(mine, "ChatGPT - Personal", /^GPT Parity/);
    await send(page, "PARITY hello");
    await said(page, "Parity says hello.").waitFor({ timeout: 60_000 });
    await settle();
    await shoot("kept-account-answer");

    // A newer release is out: the account says so, and its button installs it.
    releases.publish("0.167.0");
    await its.restart();
    await page.goto(`${its.origin}/settings/providers`);
    await LOOKS[walk.look].chooseProvider(page, "ChatGPT - Personal");
    const offered = page.getByRole("button", { name: "Update now" }).first();
    await offered.waitFor({ timeout: 60_000 });
    await shoot("kept-account-update-offered");
    await offered.click();
    await page.getByText(/v?0\.167\.0/).first().waitFor({ timeout: 90_000 });
    await offered.waitFor({ state: "detached", timeout: 60_000 });
    const next = join(its.sandbox.base, "tools", "codex", "0.167.0", "bin", "codex");
    assert.ok(existsSync(next), "the server downloaded the newer Codex");
    await settle();
    await shoot("kept-account-updated");
  } finally {
    releases.close();
    openai.close();
  }
}

/** A thread on another agent: text and a tool, a question, Stop, and a turn after it. */
async function antigravity(walk) {
  const { page, settle, shoot, sandbox } = walk;
  // A skill of the user's, which `agy` reads and the composer offers.
  const skill = join(sandbox.home, ".gemini/config/skills/parity-skill");
  mkdirSync(skill, { recursive: true });
  writeFileSync(join(skill, "SKILL.md"), "---\nname: parity-skill\ndescription: A skill for the walk.\n---\n");
  await newThread(walk);
  await pickAccount(walk, "Antigravity", /^Gemini Parity Pro/);
  await composer(page).click();
  await composer(page).pressSequentially("$parity");
  await page.getByText("A skill for the walk.").first().waitFor({ timeout: 30_000 });
  await shoot("antigravity-skill");
  await composer(page).press("Escape");
  for (const _ of "$parity") await composer(page).press("Backspace");
  await send(page, "PARITY WRITE a file");
  await said(page, "The file is written.").waitFor({ timeout: 30_000 });
  await settle();
  await page.getByRole("button", { name: /^Worked for/ }).last().click();
  await shoot("antigravity-tool-call");
  await send(page, "PARITY HOLD please");
  await said(page, "Holding until interrupted.").waitFor();
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();
  await send(page, "PARITY RECALL it");
  await said(page, "This is prompt 3.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("antigravity-after-stop");
  // A worker's thought, command and answer are read in its own thread.
  await send(page, "PARITY AGENTS please");
  await said(page, "They are at work.").waitFor({ timeout: 30_000 });
  await settle();
  await LOOKS[walk.look].openLineage(page);
  await page.getByRole("button", { name: /scout/ }).first().click();
  const pane = page.getByTestId("side-thread-pane");
  await pane.getByText("There is one file.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("antigravity-subagent-thread");
}

/**
 * Antigravity installed from its settings, on a machine that has no `agy`,
 * updated when a newer release is out, and removed again. The release comes from a server on this machine.
 */
async function installAntigravity(walk) {
  const { open, settle, shoot, another, look } = walk;
  const releases = await antigravityReleases();
  try {
    const its = await another("installer", {
      env: { TALIA_ANTIGRAVITY_RELEASES: releases.base },
      // Added and not turned on: the list shows no Antigravity before that.
      // Update checks, which a walk's server has off, ask only that server.
      settings: {
        providerInstances: { antigravity: { driver: "antigravity" } },
        enableProviderUpdateChecks: true,
      },
    });
    const page = await open(undefined, its.origin);
    await page.goto(`${its.origin}/pair#token=${its.token}`);
    await page.getByRole("button", { name: "Start", exact: true }).waitFor();
    await page.goto(`${its.origin}/settings/providers`);
    await LOOKS[look].chooseProvider(page, "Antigravity");
    const install = page.getByRole("button", { name: "Install Antigravity", exact: true });
    await install.click();
    await page.getByText(/^Installed(\.| on )/).first().waitFor({ timeout: 60_000 });
    await page.getByRole("button", { name: "Reinstall Antigravity", exact: true }).waitFor();
    await settle();
    await shoot("antigravity-installed", page);
    // Turned on, the installed program is the one that answers for the instance.
    await page.getByRole("switch", { name: /Antigravity/ }).first().click();
    await page.getByText(/v?1\.6\.1/).first().waitFor({ timeout: 30_000 });
    await settle();
    await shoot("antigravity-on", page);
    // A newer release is out: the provider says so, and its button installs it.
    releases.publish("1.6.2");
    await its.restart();
    await page.goto(`${its.origin}/settings/providers`);
    await LOOKS[look].chooseProvider(page, "Antigravity");
    const offered = page.getByRole("button", { name: "Update now" }).first();
    await offered.waitFor({ timeout: 60_000 });
    await shoot("antigravity-update-offered", page);
    await offered.click();
    await page.getByText(/v?1\.6\.2/).first().waitFor({ timeout: 90_000 });
    await offered.waitFor({ state: "detached", timeout: 60_000 });
    await settle();
    await shoot("antigravity-updated", page);
    await page.getByRole("button", { name: "Remove downloaded runtime", exact: true }).click();
    await page.getByRole("alertdialog").getByRole("button").last().click();
    await install.waitFor({ timeout: 30_000 });
    await settle();
    await shoot("antigravity-removed", page);
  } finally {
    releases.close();
  }
}

/**
 * Another login for Antigravity: a code that is refused, one that is taken, and
 * signing out. Google's page is never opened.
 */
async function antigravityLogin(walk) {
  const { page, origin, settle, shoot } = walk;
  const look = LOOKS[walk.look];
  await page.goto(`${origin}/settings/providers`);
  await look.chooseProvider(page, "Antigravity");
  const setup = accountRow(page);
  const signIn = look.signInPart(page);
  const button = (part, name) => part.getByRole("button", { name, exact: true });
  const enter = async (code) => {
    await button(signIn, "Open browser").waitFor();
    await signIn.getByLabel("Code from the Antigravity page").fill(code);
    await button(signIn, "Connect").click();
  };
  await setup.getByText("Signed in.", { exact: true }).waitFor({ timeout: 30_000 });
  await look.startSignIn(page, "Change account", null);
  await enter("4/bad");
  await page.getByText("Antigravity could not finish Google sign-in. Start sign-in again.").waitFor();
  await shoot("antigravity-login-refused");
  await look.startSignIn(page, "Change account", null);
  await enter("4/good");
  await look.signedIn(page);
  await setup.getByText("Signed in.", { exact: true }).waitFor({ timeout: 30_000 });
  await settle();
  await shoot("antigravity-login-changed");

  await button(setup, "Sign out").click();
  await page.getByText("This stops running threads that share this sign-in.").waitFor();
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await button(setup, "Sign in").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("antigravity-login-signed-out");
  await look.startSignIn(page, "Sign in", null);
  await enter("https://antigravity.google/oauth-callback?state=parity-state&code=4/good");
  await look.signedIn(page);
  await setup.getByText("Signed in.", { exact: true }).waitFor({ timeout: 30_000 });

  // What the account has left, once its usage may be read: `agy usage`.
  await page.getByRole("switch", { name: "Usage access for Antigravity" }).click();
  await page.goto(`${origin}/usage`);
  await page.getByText("Limits", { exact: true }).first().click();
  // The page first asks about the agents that nobody has answered for.
  const weekly = page.getByText("Weekly", { exact: true }).first();
  const deny = page.getByRole("button", { name: "Don't allow", exact: true });
  await weekly.or(deny).first().waitFor({ timeout: 30_000 });
  if (await deny.isVisible()) await deny.click();
  await weekly.waitFor({ timeout: 30_000 });
  await settle();
  await shoot("antigravity-limits");
  await page.goto(origin);
  await settle();
}

/**
 * Claude Code installed from its settings by Anthropic's script, on a machine
 * that has no `claude`. A `curl` of the step's own hands the script out, which
 * installs the scripted stand-in.
 */
async function installClaude(walk) {
  const { open, settle, shoot, another, look } = walk;
  const its = await another("vendor", { prepare: replaceClaudeWithItsInstaller });
  const page = await open(undefined, its.origin);
  await page.goto(`${its.origin}/pair#token=${its.token}`);
  await page.getByRole("button", { name: "Start", exact: true }).waitFor();
  await page.goto(`${its.origin}/settings/providers`);
  await LOOKS[look].chooseProvider(page, "Claude");
  await page.getByRole("button", { name: /^Install Claude/ }).click();
  await page.getByText(/^Installed(\.| on )/).first().waitFor({ timeout: 60_000 });
  await page.getByText("parity@localhost").or(page.getByText(/^Authenticated/)).first().waitFor({ timeout: 30_000 });
  await settle();
  await shoot("claude-installed", page);
}

/**
 * A fork from the first of two answers knows what was said up to there. The
 * agent's own conversation is copied, and both threads go on by themselves.
 */
async function fork(walk) {
  const { page, settle, shoot, calls } = walk;
  const say = async (text, answer) => {
    await send(page, text);
    await said(page, answer).waitFor({ timeout: 30_000 });
    await settle();
  };
  await newThread(walk);
  await say("The password is PLUM", HELLO);
  await say("The password is FIG", HELLO);
  await say("PARITY RECALL", "In .claude I recall PLUM and FIG.");
  const source = page.url();
  await said(page, "The password is PLUM").hover();
  await page.getByRole("button", { name: "Fork from this response" }).first().click();
  await page.waitForURL((url) => url.href !== source);
  await said(page, "Forked from conversation").waitFor();
  await settle();
  await shoot("forked");
  assert.equal(await said(page, "The password is FIG").count(), 0, "the fork ends where it was made");
  await say("PARITY RECALL", "In .claude I recall PLUM.");
  await say("The password is KIWI", HELLO);
  await say("PARITY RECALL", "In .claude I recall PLUM and KIWI.");
  await shoot("fork-goes-on");
  await remember(walk, "fork");
  const fork = page.url();

  await page.goto(source);
  await said(page, "In .claude I recall PLUM and FIG.").waitFor();
  await say("The password is LIME", HELLO);
  await say("PARITY RECALL", "In .claude I recall PLUM and FIG and LIME.");
  await shoot("source-goes-on");

  // What the fork did goes back with the next message there.
  const from = calls.list.length;
  await page.goto(fork);
  // The page shows what it kept before it is connected, the button too, and a press until then only
  // says "Could not merge back".
  await waitUntil(
    () => calls.list.slice(from).some(({ method, payload, chunks }) =>
      method === "orchestration.subscribeThread" && fork.endsWith(payload.threadId) && chunks > 0),
    "the page is connected",
    30_000,
  );
  await page.getByRole("button", { name: /^Merge back to/ }).click();
  await waitUntil(
    () => calls.list.slice(from).some(({ payload, status }) => payload?.type === "thread.merge_back" && status === "ok"),
    "the server took the merge",
  );
  await settle();
  await shoot("merged-back");
  await page.goto(source);
  await composer(page).waitFor();
  await say("PARITY RECALL", "In .claude I recall PLUM and FIG and LIME and KIWI.");
  await shoot("source-heard-of-it");
  await remember(walk, "forked");
}

/** A side chat knows the conversation beside it, which goes on without it. */
/** The message Claude predicts, offered in the empty composer and taken with Tab. */
async function suggestion(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "PARITY SUGGEST Run the tests");
  await said(page, HELLO).waitFor({ timeout: 30_000 });
  const offered = page.getByRole("button", { name: "Use suggested prompt" });
  await offered.waitFor();
  await settle();
  await shoot("suggested");
  await composer(page).click();
  await page.keyboard.press("Tab");
  await waitUntil(async () => (await composer(page).innerText()).includes("Run the tests"), "the suggestion in the composer");
  await shoot("suggestion-taken");
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
}

/** A subagent Claude started itself is a thread of its own, opened beside the conversation. */
async function claudeSubagent(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "PARITY AGENT please");
  await said(page, "The agent found one file.").waitFor({ timeout: 30_000 });
  await settle();
  await page.getByRole("button", { name: /Previous agents/ }).click();
  await page.getByRole("button", { name: /Look around/ }).first().click();
  const pane = page.getByTestId("side-thread-pane");
  await pane.getByText("Look at the files").waitFor();
  await pane.getByText("There is one file, a README.").waitFor();
  await settle();
  await shoot("subagent");
  await LOOKS[walk.look].closeThreadPane(page, "Look around");
  await pane.waitFor({ state: "hidden" });
}

/** Claude schedules a wakeup: the thread waits for it, and what Claude then says arrives while it is open. */
async function claudeWakeup(walk) {
  const { page, sandbox, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "PARITY WAKEUP please");
  await said(page, "I will look again.").waitFor({ timeout: 30_000 });
  // What the thread waits for.
  await page.getByText("Scheduled wakeup").first().waitFor();
  await settle();
  await shoot("wakeup-waiting");
  // The CLI fires it when the walk says, not a minute later.
  writeFileSync(`${sandbox.claudeLog}.go`, "");
  await said(page, "Looking again.").waitFor({ timeout: 30_000 });
  await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
  await settle();
  await shoot("wakeup-fired");
}

/** A workflow Claude runs itself: its card, its agents and the person's Stop. */
async function claudeWorkflow(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "PARITY WORKFLOW please");
  await said(page, "The review runs in the background.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("workflow-running");
  // The row under Lineage opens the workflow's own thread beside this one.
  await page.getByRole("button", { name: /parity-review/ }).first().click();
  const pane = page.getByTestId("side-thread-pane");
  await pane.getByText("Workflow started").waitFor();
  await pane.getByText("name: 'parity-review'").waitFor();
  await pane.getByText("2 agents · 2 working").waitFor();
  await shoot("workflow-agents");
  await pane.getByRole("button", { name: /read the sources/ }).click();
  await LOOKS[walk.look].parentNamed(pane).waitFor();
  // What its transcript file holds, which Claude does not send.
  await pane.getByText("The sources read well.").waitFor();
  await settle();
  await shoot("workflow-agent");
  // Closing the agent's tab leaves the workflow's, which has the Stop.
  await LOOKS[walk.look].closeThreadPane(page, "read the sources");
  await pane.getByText("Workflow started").waitFor();
  await pane.getByRole("button", { name: "Stop entire workflow" }).click();
  await said(page, "The review was stopped.").waitFor({ timeout: 30_000 });
  await pane.getByRole("button", { name: "Stop entire workflow" }).waitFor({ state: "hidden" });
  await settle();
  await shoot("workflow-stopped");
  await LOOKS[walk.look].closeThreadPane(page, "Workflow · parity-review");
  await pane.waitFor({ state: "hidden" });
}

async function sideChat(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "The password is PLUM");
  await said(page, HELLO).waitFor({ timeout: 30_000 });
  await settle();
  await composer(page).click();
  await composer(page).pressSequentially("/side");
  await page.getByRole("option", { name: /^\/side/ }).click();
  await page.getByRole("button", { name: "Submit message" }).click();
  const pane = page.getByTestId("side-thread-pane");
  await composer(pane).waitFor();
  const ask = async (text, answer) => {
    await composer(pane).click();
    await composer(pane).pressSequentially(text);
    await pane.getByRole("button", { name: "Submit message" }).click();
    await pane.getByText(answer).last().waitFor({ timeout: 30_000 });
    await settle();
  };
  await ask("PARITY RECALL", "In .claude I recall PLUM.");
  await ask("The password is FIG", HELLO);
  await shoot("side-chat");
  await LOOKS[walk.look].closeSideChat(page);
  await pane.waitFor({ state: "detached" });
  await send(page, "PARITY RECALL");
  await said(page, "In .claude I recall PLUM.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("side-chat-closed");
  await remember(walk, "side");
}

/** Whether the element can be seen without scrolling. */
const inView = (locator) =>
  locator.evaluate((element) => {
    const box = element.getBoundingClientRect();
    return box.height > 0 && box.top >= 0 && box.bottom <= window.innerHeight;
  });

/**
 * Words from a message far up in a long thread are searched for by somebody who
 * has not had the thread open: the thread opens there, not at its end.
 */
async function find(walk) {
  const { page, settle, shoot, detail, calls } = walk;
  const words = "The zebra keeps the ledger";
  await newThread(walk);
  const answers = page.getByRole("region", { name: "Conversation" }).getByText(HELLO);
  for (let turn = 1; turn <= 14; turn += 1) {
    const message = turn === 2 ? words : `Message ${turn} of a searched thread`;
    await send(page, message);
    await said(page, message).waitFor();
    await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
    await answers.last().waitFor();
    await settle(400);
  }
  await newThread(walk);

  const fresh = await walk.open(await page.context().cookies());
  await fresh.goto(walk.origin);
  const search = fresh.getByRole("combobox", { name: "Search threads" });
  await search.waitFor();
  await settle();
  await search.click();
  await search.fill("zebra ledger");
  const results = fresh.getByRole("listbox", { name: "Thread search results" }).getByRole("option");
  await results.first().waitFor();
  await shoot("searched", fresh);
  assert.equal(await results.count(), 1, "one thread has these words");
  const from = calls.list.length;
  await results.first().click();
  const found = fresh.getByRole("region", { name: "Conversation" }).getByText(words, { exact: false }).first();
  await found.waitFor();
  await settle();
  await shoot("found-message", fresh);
  detail(`calls after the click: ${calls.list.slice(from).map((call) => call.method)}`);
  await waitUntil(() => inView(found), "the message with the words is on the screen");
  const last = fresh.getByRole("region", { name: "Conversation" }).getByText("Message 14 of a searched thread");
  assert.ok((await last.count()) === 0 || !(await inView(last.first())), "the thread did not open at its end");
  await fresh.context().close();
}

/**
 * Until the terminal shows the shell's prompt. The app puts the input of a terminal
 * on the page before it has loaded what reads it, and drops what is typed until the
 * shell's output is there: waiting for the input alone loses keys.
 */
const prompt = (page) => page.locator("pre.sr-only").filter({ hasText: /\$\s*$/ }).first().waitFor({ state: "attached" });

/** A shell in a thread's drawer: typing, a running command, resizing, a reload, closing. */
async function terminal(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "A thread for a terminal");
  await said(page, HELLO).waitFor();
  await LOOKS[walk.look].openTerminal(page);
  const input = page.getByRole("textbox", { name: "Terminal input" });
  // The canvas draws the screen; this element holds its text.
  const screen = page.locator("pre.sr-only");
  const shows = (text) => screen.filter({ hasText: text }).first().waitFor({ state: "attached" });
  const type = async (line) => {
    // The canvas over the input takes the clicks of a mouse.
    await input.focus();
    await page.keyboard.type(line);
    await page.keyboard.press("Enter");
  };
  const columns = async (mark) => {
    const answer = new RegExp(`${mark}=\\d+ (\\d+)`);
    await type(`echo ${mark}=$(stty size)`);
    await shows(answer);
    return Number(answer.exec(await screen.filter({ hasText: answer }).first().textContent())[1]);
  };
  await prompt(page);
  await shoot("terminal");
  await type("echo talia-$((40+2))");
  await shows("talia-42");
  const wide = await columns("wide");

  const busy = page.getByLabel(/terminal process(es)? running/).first();
  await type("sleep 30");
  await busy.waitFor();
  await shoot("terminal-busy");
  await input.focus();
  await page.keyboard.press("Control+c");
  await busy.waitFor({ state: "hidden" });

  const size = page.viewportSize();
  await page.setViewportSize({ width: 1000, height: size.height });
  await settle(1_000);
  const narrow = await columns("narrow");
  assert.ok(narrow < wide, `the shell sees the new width: ${wide} then ${narrow}`);
  await page.setViewportSize(size);

  await page.reload();
  await shows("talia-42");
  await settle();
  await shoot("terminal-after-reload");
  // The question hides the page behind it, so it has to be answered before anything counts as gone.
  await page.getByRole("button", { name: /^Close Terminal/i }).first().click();
  await page.getByRole("button", { name: "Confirm", exact: true }).click();
  await input.waitFor({ state: "detached" });
  const calls = walk.calls.lines().filter((line) => /terminal/i.test(line) && /^(FAILS|missing)/.test(line));
  assert.deepEqual(calls, [], "every terminal call is answered");
  await remember(walk, "terminal");
}

/**
 * A server started in a terminal is listed beside the thread and stopped from
 * there. A program in the terminal shows on the diagnostics page, which reads
 * the processes while it is open, and is ended from there.
 */
async function diagnostics(walk) {
  const { page, origin, settle, shoot, sandbox } = walk;
  await newThread(walk);
  await send(page, "A thread with a server and a long command");
  await said(page, HELLO).waitFor();
  const tab = await LOOKS[walk.look].conversationTab(page);
  await LOOKS[walk.look].openTerminal(page);
  const input = page.getByRole("textbox", { name: "Terminal input" });
  const type = async (line) => {
    await input.focus();
    await page.keyboard.type(line);
    await page.keyboard.press("Enter");
  };
  await prompt(page);

  const port = await new Promise((done) => {
    const probe = createServer().listen(0, "127.0.0.1", () => {
      const { port } = probe.address();
      probe.close(() => done(port));
    });
  });
  const script = join(sandbox.dir, "walk-server.js");
  writeFileSync(
    script,
    `require("node:http").createServer((_, answer) => answer.end("<title>walk</title>")).listen(${port}, "127.0.0.1");`,
  );
  await type(`'${process.execPath}' '${script}' &`);
  const reached = () =>
    fetch(`http://127.0.0.1:${port}/`).then(
      () => true,
      () => false,
    );
  await waitUntil(reached, "the server answers");

  await LOOKS[walk.look].showConversation(page, tab);
  const stop = page.getByRole("button", { name: `Stop localhost:${port}` });
  await stop.waitFor({ timeout: 30_000 });
  await shoot("local-server");
  // The button shows while the pointer is over the server.
  await page.getByRole("button", { name: new RegExp(`^localhost:${port} `) }).hover();
  await stop.click();
  await waitUntil(async () => !(await reached()), "the server is stopped");
  await stop.waitFor({ state: "detached" });
  await LOOKS[walk.look].showTerminal(page);

  // The page lists each process twice: in the monitor's tree and among the
  // live processes, which another call reads. A command is ended from each.
  for (const [seconds, list] of [["4321", "first"], ["4322", "last"]]) {
    await type(`sleep ${seconds}`);
    const sleeping = () =>
      readdirSync("/proc").find((entry) => {
        if (!/^\d+$/.test(entry)) return false;
        try {
          const words = readFileSync(`/proc/${entry}/cmdline`, "utf8");
          const environment = readFileSync(`/proc/${entry}/environ`, "utf8");
          return words === `sleep\0${seconds}\0` && environment.includes(sandbox.dir);
        } catch {
          return false; // ended meanwhile, or somebody else's
        }
      });
    await waitUntil(sleeping, "the command runs");
    const pid = sleeping();

    const thread = page.url();
    await page.goto(`${origin}/settings/diagnostics`);
    const row = LOOKS[walk.look].processRows(page, pid);
    const interrupt = row.getByRole("button", { name: "Send SIGINT" });
    await waitUntil(async () => (await interrupt.count()) === 2, "both lists show the command", 30_000);
    // The monitor sends every second, so the sockets are never quiet.
    await settle(500, 1_000);
    await shoot(`diagnostics-${seconds}`);
    await interrupt[list]().click();
    await waitUntil(() => sleeping() === undefined, "the command has ended");
    // The list that was clicked reads again; as upstream's page, the monitor's
    // tree does not make the other list do so.
    await waitUntil(async () => (await interrupt.count()) < 2, "the command has left the list", 30_000);
    await page.goto(thread);
    await LOOKS[walk.look].showTerminal(page);
    await prompt(page);
  }
  // A terminal left in front would be in front of every later step.
  await LOOKS[walk.look].showConversation(page, tab);
  const calls = walk.calls.lines().filter((line) => /signalProcess|stopLocalServer|ResourceTelemetry|DiscoveredLocal/.test(line));
  assert.deepEqual(calls.filter((line) => /^(FAILS|missing)/.test(line)), [], "every one of the calls is answered");
  assert.ok(calls.some((line) => line.includes("server.signalProcess")), "the page signaled through the server");
}

/**
 * A machine short of memory: the sidebar warns, names the agent that uses the
 * most and marks its thread. The server reads the machine's load from made-up
 * files; the agent's processes are its real ones.
 */
async function memoryWarning(walk) {
  const { page, settle, shoot, sandbox } = walk;
  const machine = join(sandbox.dir, "short-of-memory");
  mkdirSync(join(machine, "proc/pressure"), { recursive: true });
  const stalls = (full) => `some avg10=${full} avg60=${full}\nfull avg10=${full} avg60=${full}\n`;
  writeFileSync(join(machine, "proc/meminfo"), "MemTotal: 16777216 kB\nMemAvailable: 524288 kB\n");
  writeFileSync(join(machine, "proc/pressure/memory"), stalls("50.00"));
  writeFileSync(join(machine, "proc/pressure/cpu"), stalls("0.00"));
  writeFileSync(join(machine, "proc/pressure/io"), stalls("0.00"));
  // Whatever agent the draft has: run alone, the menu may hold only one.
  await newThread(walk, { account: null });
  sandbox.env.TALIA_PRESSURE_ROOT = machine;
  try {
    await walk.restart();
    await page.reload();
    await settle();
    await send(page, "A thread on a machine short of memory");
    await said(page, HELLO).waitFor();
    // The thread's row: its agent uses the most.
    const mark = page.getByRole("img", { name: /^Using .+ while this machine is low on memory/ });
    await mark.first().waitFor({ timeout: 30_000 });
    // The redesigned look keeps a second sidebar footer out of sight.
    const warning = page.getByRole("button", { name: / is low on memory$/ });
    await warning.filter({ visible: true }).first().click();
    await page.getByText("Agents keep waiting while the system frees up memory").waitFor();
    await page.getByRole("listitem").filter({ hasText: /\d (KB|MB|GB)/ }).first().waitFor();
    await settle(500, 1_000);
    await shoot("memory-warning");
    await page.getByRole("button", { name: "For 1 hour" }).click();
    await waitUntil(async () => (await warning.count()) === 0, "the warning is dismissed");
  } finally {
    delete sandbox.env.TALIA_PRESSURE_ROOT;
    await walk.restart();
  }
}

/**
 * What the server warns of is listed on the diagnostics page: here a key
 * binding that cannot be read, in a file that changes while the server runs.
 */
async function loggedWarning(walk) {
  const { page, origin, settle, shoot, sandbox } = walk;
  const file = join(sandbox.base, "userdata", "keybindings.json");
  const before = existsSync(file) ? readFileSync(file, "utf8") : "[]";
  writeFileSync(file, JSON.stringify([{ key: "mod+nothing+at+all", command: "no.such.command" }]));
  const warning = page.getByText(/ignoring invalid keybinding entry/).first();
  try {
    // The server notices the change a moment later, and the page asks once.
    await waitUntil(async () => {
      await page.goto(`${origin}/settings/diagnostics`);
      return warning.waitFor({ timeout: 12_000 }).then(() => true, () => false);
    }, "the warning is listed", 60_000);
    await warning.scrollIntoViewIfNeeded();
    await settle(500, 1_000);
    await shoot("logged-warning");
  } finally {
    writeFileSync(file, before);
    await page.goto(origin);
  }
}

/** A collector named in the environment gets all three signals, and the settings say where they go. */
async function telemetryExport(walk) {
  const { page, origin, settle, shoot, sandbox } = walk;
  const got = new Map();
  const collector = createHttpServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      got.set(request.url, (got.get(request.url) ?? "") + Buffer.concat(chunks).toString());
      response.writeHead(200).end();
    });
  });
  await new Promise((resolve) => collector.listen(0, "127.0.0.1", resolve));
  const address = `http://127.0.0.1:${collector.address().port}`;
  const set = {
    OTEL_EXPORTER_OTLP_ENDPOINT: address,
    OTEL_EXPORTER_OTLP_PROTOCOL: "http/json",
    T3CODE_OTLP_EXPORT_INTERVAL_MS: "500",
  };
  Object.assign(sandbox.env, set);
  try {
    await walk.restart();
    // The form is for one environment, which the address names.
    const { environmentId } = await (await fetch(`${origin}/.well-known/t3/environment`)).json();
    await page.goto(`${origin}/settings/diagnostics?machine=${environmentId}`);
    const running = page.getByText(`Running: ${address}/v1/traces`);
    await running.waitFor({ timeout: 30_000 });
    await running.scrollIntoViewIfNeeded();
    await settle(500, 1_000);
    await shoot("telemetry-export");
    const sent = (signal, text) => got.get(`/v1/${signal}`)?.includes(text);
    await waitUntil(
      () => sent("traces", "ws.rpc.") && sent("metrics", "t3_rpc_requests_total") && sent("logs", "ready on"),
      "the collector has all three signals",
      30_000,
    );
  } finally {
    for (const name of Object.keys(set)) delete sandbox.env[name];
    await walk.restart();
    await page.goto(origin);
    collector.closeAllConnections();
    collector.close();
  }
}

/** With `NODE_USE_ENV_PROXY` in its environment, the server's requests go to the proxy named there. */
async function companyProxy(walk) {
  // A stand-in for the proxy. Nothing is behind it: it answers what it is to send on itself.
  const asked = [];
  const proxy = createHttpServer((request, response) => {
    request.resume();
    request.on("end", () => {
      asked.push({ url: request.url, login: request.headers["proxy-authorization"] });
      response.writeHead(200).end();
    });
  });
  proxy.on("connect", (_request, socket) => {
    socket.on("error", () => {});
    socket.end("HTTP/1.1 502 Bad Gateway\r\n\r\n");
  });
  await new Promise((resolve) => proxy.listen(0, "127.0.0.1", resolve));
  const address = `http://walk:proxy-secret@127.0.0.1:${proxy.address().port}`;
  let other;
  try {
    other = await walk.another("behind a proxy", {
      env: {
        NODE_USE_ENV_PROXY: "1",
        HTTP_PROXY: address,
        HTTPS_PROXY: address,
        // The lower-case names come first.
        http_proxy: address,
        https_proxy: address,
        // A name that nothing resolves: only the proxy can be given it.
        OTEL_EXPORTER_OTLP_ENDPOINT: "http://collector.invalid:4318",
        OTEL_EXPORTER_OTLP_PROTOCOL: "http/json",
        T3CODE_OTLP_EXPORT_INTERVAL_MS: "500",
      },
    });
    const sent = () => asked.find(({ url }) => url.startsWith("http://collector.invalid:4318/v1/"));
    await waitUntil(sent, "the proxy is asked to send the telemetry on", 30_000);
    const login = Buffer.from("walk:proxy-secret").toString("base64");
    assert.equal(sent().login, `Basic ${login}`);
    const log = readFileSync(other.sandbox.serverLog, "utf8");
    assert.ok(!log.includes("proxy-secret") && !log.includes(login), "the proxy's password is in the log");
  } finally {
    await other?.stop();
    proxy.closeAllConnections();
    proxy.close();
  }
}

/** What a phone shows one after the other: a changed file, the threads, the settings. */
async function smallWindow(walk) {
  const { page, settle, shoot } = walk;
  await page.getByRole("button", { name: /^Worked for/ }).first().click();
  await page.getByRole("button", { name: "Changed 1 file" }).first().click();
  await settle(800);
  await shoot("small-turn");
  await page.getByRole("button", { name: "Open diff" }).first().click();
  await settle();
  await shoot("small-panel");
  await LOOKS[walk.look].closePanel(page);
  await LOOKS[walk.look].openThreads(page);
  await settle(800);
  await shoot("small-threads");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await settle();
  await shoot("small-settings");
}

/** A task that a request from outside starts: made on the page, called, listed, and its URL replaced. */
async function webhookTask(walk) {
  const { page, origin, settle, shoot } = walk;
  // By name: the settings are a dialog themselves.
  const dialog = page.getByRole("dialog", { name: /^((New|Edit) (scheduled )?task|Deliveries)/ });
  const address = () => page.getByRole("textbox", { name: "Webhook URL" });
  const actions = async (item) => {
    await page.getByRole("button", { name: "Actions for Walk hook" }).click();
    await page.getByRole("menuitem", { name: item }).click();
  };
  const call = (url) =>
    fetch(url, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ note: "from outside" }) });

  await page.goto(`${origin}/settings/scheduled-tasks`);
  await page.getByRole("button", { name: "New task" }).first().click();
  await dialog.getByRole("textbox", { name: "Name" }).fill("Walk hook");
  await dialog.getByRole("textbox", { name: "Prompt" }).fill("Say what came in: {{body.note}}");
  await dialog.getByRole("button", { name: "On webhook" }).click();
  await dialog.getByText("The URL appears after you save.").waitFor();
  await dialog.getByRole("button", { name: "Create task" }).click();
  await dialog.waitFor({ state: "hidden" });

  await actions("Edit");
  const url = await address().inputValue();
  assert.match(url, /\/api\/hooks\/[^/]+\/[\w-]{43}$/);
  await shoot("webhook-url");
  const accepted = await call(url);
  assert.equal(accepted.status, 202, "the request is taken");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await dialog.waitFor({ state: "hidden" });

  await actions("Deliveries");
  await dialog.getByRole("button", { name: /Ran/ }).first().click();
  await dialog.getByText("Prompt sent to the agent").waitFor();
  await dialog.getByText("from outside").first().waitFor();
  await settle();
  await shoot("webhook-delivery");
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "hidden" });

  await actions("Edit");
  await dialog.getByRole("button", { name: "Rotate" }).click();
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await waitUntil(async () => (await address().inputValue()) !== url, "the URL is replaced");
  assert.equal((await call(url)).status, 404, "the old URL is dead");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await dialog.waitFor({ state: "hidden" });

  await actions("Delete");
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await page.getByRole("button", { name: "Actions for Walk hook" }).waitFor({ state: "hidden" });
  await page.goto(origin);
}

/** Voice settings with no engine here: the page says so and offers no model, and no error. */
async function voiceSettings(walk) {
  const { page, origin, settle, shoot } = walk;
  await page.goto(`${origin}/settings/voice`);
  await settle();
  await page.getByRole("combobox", { name: "Transcribe with", exact: true }).click();
  // Off comes first; this machine is the only environment.
  await page.getByRole("option").nth(1).click();
  // This machine has a Node.js to run a model with: the models are offered, and
  // none is here yet. Nothing is downloaded for showing them.
  await page.getByRole("button", { name: "Advanced" }).click();
  const models = page.getByRole("group", { name: "Models", exact: true });
  await models.getByRole("button", { name: "Download" }).first().waitFor();
  assert.equal(await page.getByText("can’t transcribe audio").count(), 0);
  await settle();
  await shoot("voice-settings");
  // Reading aloud with a model there: the same machine runs one, so its models
  // are offered, with the one that times words.
  await page.getByRole("combobox", { name: "Read-aloud provider", exact: true }).click();
  // A model on an environment is named by the environment; this is the only one.
  await page.getByRole("group", { name: "On an environment" }).getByRole("option").click();
  const voices = page.getByRole("region", { name: "Read-aloud models", exact: true });
  await voices.getByRole("button", { name: "Download" }).first().waitFor();
  await page.getByText("Word timing", { exact: true }).waitFor();
  assert.equal(await page.getByText("cannot run here").count(), 0);
  await settle();
  await voices.scrollIntoViewIfNeeded();
  await shoot("voice-settings-read-aloud");
  // Off again, so later steps see replies as before.
  await page.getByRole("combobox", { name: "Read-aloud provider", exact: true }).click();
  await page.getByRole("option", { name: "Off", exact: true }).click();
}

const SETTINGS = [
  "general", "appearance", "keybindings", "chat", "threads", "diffs", "projects", "providers",
  "tools", "secrets", "source-control", "worktrees", "storage", "scheduled-tasks", "browser",
  "integrations", "devices", "snap-shot", "voice", "labs", "beta", "archived", "connections",
  "access", "diagnostics", "maintenance", "about", "open-source-licenses",
];

/**
 * The calls a settings page makes that no feature answers, and why that does no
 * harm. Any other one fails the step.
 */
const UNANSWERED = {
  // Comes from a thread an earlier step left open behind the settings.
  "workspace.taskFolder": "no task folders, which is right for a plain project",
  "provider.install.subscribe": "nothing is installed from here: idle",
};

/** A text of loading, and one of an error nobody can do anything with. */
const LOADING =
  /\b(Loading|Checking|Discovering|Collecting|Fetching|Scanning|Connecting|Detecting)\b[^|]{0,60}(…|\.\.\.)|\bWaiting for\b|^(\.\.\.|…)$/;
const BROKEN =
  /\w+\.\w+ is not available on this server yet|Defect|SchemaError|_tag|\[object |\bundefined\b|\bNaN\b|An error occurred|went wrong|Unknown request|Failed to|Could not/;

const traceFile = (sandbox) => join(sandbox.base, "userdata", "logs", "server.trace.ndjson");

/**
 * The records of the server's trace file and of the ten it put aside, which the
 * diagnostics page reads as well: a long walk fills more than one.
 */
function traced(sandbox) {
  const file = traceFile(sandbox);
  const files = [...Array.from({ length: 10 }, (_, older) => `${file}.${10 - older}`), file];
  return files.filter(existsSync).flatMap((path) =>
    readFileSync(path, "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line)));
}

/**
 * What the diagnostics page quotes: what the calls that failed said (the server's
 * own in their `exit`, those that the web app sent in their `status`, as
 * OpenTelemetry has it), and the warnings and errors of the server's log.
 */
function quotedFailures(sandbox) {
  return traced(sandbox).flatMap(({ exit, status, events = [] }) => {
    const logged = events.filter(({ attributes }) => /^(WARN|ERROR|FATAL)/i.test(attributes?.["effect.logLevel"] ?? ""));
    const said = logged.map((event) => event.name);
    if (exit?._tag === "Failure") said.push(exit.cause);
    if (status?.code === "2") said.push(status.message ?? "Failure");
    return said;
  });
}

/**
 * Every page of the settings, with a second Claude account and MCP servers of
 * both: none is left loading, none shows a raw error, and the server is asked
 * for nothing that is missing without a reason.
 */
async function everySettingsPage(walk) {
  const { page, origin, settle, shoot, sandbox, detail } = walk;
  const server = (name) => JSON.stringify({ mcpServers: { [name]: { command: name } } });
  writeFileSync(join(sandbox.home, ".claude.json"), server("walk-server"));
  mkdirSync(join(sandbox.dir, "claude-other"), { recursive: true });
  writeFileSync(join(sandbox.dir, "claude-other", ".claude.json"), server("other-server"));
  const logged = () => readFileSync(sandbox.serverLog, "utf8");
  const registry = await serveRegistry(walk);
  const began = Date.now();
  // A fresh load: what a step before had open would be read again after the
  // restart below, from a GitHub that step has closed.
  await page.goto(origin);
  await settle();
  // From before the restart, after which the server names every missing call anew.
  const before = logged().length;
  // With Codex, whether or not the step of Codex came before.
  addCodex(sandbox);
  // Signed in with its key, also after the step of another login left a ChatGPT account.
  rmSync(join(sandbox.home, ".codex", "auth.json"), { force: true });
  await addAccount(walk);

  const wrong = [];
  const check = async (name) => {
    const shown = LOOKS[walk.look].settingsShown(page);
    await shown.first().waitFor();
    const spinners = shown.locator('[role="status"][aria-label="Loading"], [data-slot="skeleton"]').filter({ visible: true });
    // The sockets can be quiet while a busy machine is still at an answer, so a
    // page has a while to stop saying that it loads. What is left then, stays.
    const loading = async () =>
      (await spinners.count()) > 0 ||
      (await shown.allInnerTexts()).join("\n").split("\n").some((line) => LOADING.test(line.trim()));
    const since = Date.now();
    while (Date.now() - since < 30_000 && (await loading())) await delay(500);
    if (Date.now() - since > 500) detail(`${name}: was loading for ${Date.now() - since} ms after it was quiet`);
    const body = (await shown.allInnerTexts()).join("\n");
    // The diagnostics page quotes what failed, as the trace file says it.
    const quoted = name === "diagnostics" ? quotedFailures(sandbox) : [];
    for (const line of body.split("\n").map((line) => line.trim())) {
      const broken = BROKEN.test(line) && !quoted.some((cause) => cause.includes(line));
      if (LOADING.test(line) || broken) wrong.push(`${name}: ${line.slice(0, 200)}`);
    }
    const spinning = await spinners.count();
    if (spinning > 0) {
      wrong.push(`${name}: ${spinning} spinners or placeholders`);
      // Which ones, and what they are part of.
      const where = (all) => all.map((one) => one.parentElement.parentElement.outerHTML.slice(0, 600));
      detail(`${name}: ${(await spinners.evaluateAll(where)).join("\n  ")}`);
    }
    await shoot(`settings-${name}`);
  };
  const visit = async (name) => {
    await page.goto(`${origin}/settings/${name}`);
    // The resource monitor sends every second, so that page is never quiet.
    await settle(2_500, name === "diagnostics" ? 5_000 : 25_000);
  };
  // The redesigned app has one page more.
  for (const name of walk.look === "redesign" ? [...SETTINGS, "layout"] : SETTINGS) {
    // The calls of this step are in the server's trace file, and the page counts all that is
    // there, also what was put aside. A walk of few steps has not filled the file: it is put
    // aside here. The page's lists have ten places, which the web app's own spans can fill.
    if (name === "diagnostics") {
      const file = traceFile(sandbox);
      const recorded = traced(sandbox);
      const calls = recorded.filter((record) => record.name.startsWith("ws.rpc.") && Number(record.startTimeUnixNano) / 1e6 >= began);
      assert.ok(calls.length > 0, `none of the ${recorded.length} records in the trace files is a call of this step`);
      if (!existsSync(`${file}.1`)) renameSync(file, `${file}.1`);
      await visit(name);
      await page.getByRole("heading", { name: "Top Span Names" }).waitFor();
      const count = LOOKS[walk.look].spanCount(page);
      const counted = async () => Number((await count.innerText()).replaceAll(/\D/g, ""));
      await waitUntil(async () => (await counted()) >= recorded.length, `the page counts the ${recorded.length} records`);
      // What is recorded from now on is in a file of its own.
      await waitUntil(() => existsSync(file), "the trace file is made again");
    } else {
      await visit(name);
    }
    await check(name);
    if (name === "tools") {
      await page.getByText("walk-server").first().waitFor();
      await page.getByText("other-server").first().waitFor();
    }
  }
  // The sign-in of a provider that was only just added.
  await visit("providers");
  await page.getByRole("button", { name: "Add provider" }).first().click();
  await settle();
  await page.getByRole("button", { name: "Show more" }).click();
  await settle();
  await page.getByText("Walk Agent").first().waitFor();
  await check("add-provider");
  await page.getByRole("button", { name: "Sign in to Codex" }).click();
  await settle();
  await check("add-provider-sign-in");
  // An agent that can be installed from here names the account too.
  await page.getByText(/^Signed in(\.| as)/).first().waitFor();
  await page.keyboard.press("Escape");

  const since = logged().slice(before);
  const missed = [...new Set(Array.from(since.matchAll(/missing {2}(\S+) \(/g), (found) => found[1]))];
  assert.deepEqual(missed.filter((method) => !(method in UNANSWERED)), [], "calls nobody answers that are not on the list");
  // A listed call may refuse, in its own error; nothing else may fail.
  const failed = Array.from(since.matchAll(/^.*(failed|defect) {3}(\S+):.*$/gm));
  assert.deepEqual(failed.filter(([, kind, method]) => kind === "defect" || !(method in UNANSWERED)).map(([line]) => line), [], "calls that failed");
  assert.deepEqual(wrong, [], "pages left loading or showing an error");
  registry.close();
  await page.goto(origin);
}

/** What the stand-in for the ACP Registry lists. */
const REGISTRY_AGENTS = [
  {
    id: "walk-agent",
    name: "Walk Agent",
    version: "1.0.0",
    description: "Answers the walk.",
    distribution: { npx: { package: "walk-agent@1.0.0" } },
  },
  {
    id: "other-agent",
    name: "Another One",
    version: "2.0.0",
    description: "Not the one asked for.",
    distribution: { npx: { package: "other-agent@2.0.0" } },
  },
];

/** The agent the registry's `npm` installs: it answers every prompt the same. */
const WALK_AGENT = `import { execFileSync, spawn } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";
const send = (message) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\\n");
let waiting;
const answers = ({ id, params }, text) => {
  const content = { type: "text", text };
  const update = { sessionUpdate: "agent_message_chunk", content };
  send({ method: "session/update", params: { sessionId: params.sessionId, update } });
  send({ id, result: { stopReason: "end_turn" } });
};
let servers = [];
// It takes no MCP over HTTP: the server's tools are reached through the command
// it was given, and through the one its environment names.
const reaches = async (asked) => {
  const own = servers.find(({ name }) => name === "talia");
  const env = { ...process.env, ...Object.fromEntries(own.env.map(({ name, value }) => [name, value])) };
  const bridge = spawn(own.command, own.args, { env, stdio: ["pipe", "pipe", "inherit"] });
  const lines = createInterface({ input: bridge.stdout })[Symbol.asyncIterator]();
  const ask = async (message) => {
    bridge.stdin.write(JSON.stringify({ jsonrpc: "2.0", ...message }) + "\\n");
    while (message.id !== undefined) {
      const answer = JSON.parse((await lines.next()).value);
      if (answer.id === message.id) return answer;
    }
  };
  const clientInfo = { name: "walk", version: "1" };
  await ask({ id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo } });
  await ask({ method: "notifications/initialized" });
  const called = await ask({ id: 2, method: "tools/call", params: { name: "orchestrator_capabilities", arguments: {} } });
  bridge.stdin.end();
  const args = ["acp-mcp-call", "orchestrator_capabilities", "{}"];
  const typed = JSON.parse(execFileSync(process.env.T3_ACP_MCP_NODE, args, { encoding: "utf8" }));
  const bridged = called.result !== undefined && called.result.isError !== true;
  answers(asked, "Through the bridge: " + bridged + ". From the shell: " + (typed.isError !== true) + ".");
};
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params, result } = JSON.parse(line);
  if (method === "initialize") {
    const agentCapabilities = { loadSession: true, providers: {}, sessionCapabilities: { list: {}, delete: {} } };
    send({ id, result: { protocolVersion: 1, agentCapabilities, authMethods: [] } });
  } else if (method === "session/new") {
    servers = params.mcpServers;
    send({ id, result: { sessionId: "walk-session" } });
  } else if (method === "session/list") {
    const kept = { sessionId: "kept-session", cwd: params.cwd, title: "A talk the agent kept" };
    const older = { sessionId: "older-session", cwd: params.cwd, title: "An older talk" };
    send({ id, result: { sessions: [kept, older] } });
  } else if (method?.startsWith("providers/")) {
    const at = new URL("walk-providers.json", import.meta.url);
    let current = existsSync(at)
      ? JSON.parse(readFileSync(at, "utf8"))
      : { apiType: "openai", baseUrl: "https://router.example.test/v1" };
    if (method === "providers/set") current = { apiType: params.apiType, baseUrl: params.baseUrl };
    if (method === "providers/disable") current = null;
    writeFileSync(at, JSON.stringify(current));
    const provider = { providerId: "walk-router", supported: ["openai"], required: false, current };
    send({ id, result: method === "providers/list" ? { providers: [provider] } : {} });
  } else if (method === "session/load") {
    for (const [sessionUpdate, text] of [["user_message_chunk", "What did we decide?"], ["agent_message_chunk", "We decided to keep it."]]) {
      const update = { sessionUpdate, content: { type: "text", text } };
      send({ method: "session/update", params: { sessionId: params.sessionId, update } });
    }
    send({ id, result: {} });
  } else if (method === "session/prompt") {
    if (params.prompt.some(({ text }) => text?.includes("open your page"))) {
      waiting = { id, params };
      const page = { mode: "url", url: "https://sign-in.example.test/walk", elicitationId: "walk-page" };
      const asked = { sessionId: params.sessionId, message: "Sign in to the walk router", ...page };
      send({ id: "walk-asks", method: "elicitation/create", params: asked });
    } else if (params.prompt.some(({ text }) => text?.includes("reach for the server"))) {
      await reaches({ id, params });
    } else answers({ id, params }, "The registry agent answers.");
  } else if (id === "walk-asks" && !method) {
    answers(waiting, "The page was answered with " + result?.action + ".");
  } else if (id !== undefined) {
    send({ id, result: {} });
  }
}
`;

/** An agent over ACP that is signed in to: its first try fails. */
const WALK_SIGN_IN = String.raw`
import { existsSync, rmSync, writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [state] = process.argv.slice(2);
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method } = JSON.parse(line);
  if (id === undefined) continue;
  let answer = { error: { code: -32601, message: "Method not found" } };
  if (method === "initialize") answer = { result: {
    protocolVersion: 1,
    agentInfo: { name: "walk-sign-in", version: "1.0.0" },
    agentCapabilities: { auth: { logout: {} } },
    authMethods: [{ id: "web", name: "Walk account" }],
  } };
  if (method === "authenticate") {
    if (existsSync(state + ".tried")) {
      writeFileSync(state, "");
      answer = { result: {} };
    } else {
      writeFileSync(state + ".tried", "");
      answer = { error: { code: -32603, message: "The walk's sign-in server said no." } };
    }
  }
  if (method === "logout") {
    rmSync(state, { force: true });
    answer = { result: {} };
  }
  if (method === "session/new") answer = existsSync(state)
    ? { result: { sessionId: "walk" } }
    : { error: { code: -32000, message: "Authentication required" } };
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...answer }) + "\n");
}
`;

/** A person signs in to an agent they added by a command, and out again. */
async function acpSignIn(walk) {
  const { page, sandbox, origin, settle, shoot } = walk;
  const look = LOOKS[walk.look];
  const agent = join(sandbox.dir, "walk-sign-in.mjs");
  writeFileSync(agent, WALK_SIGN_IN);
  const file = join(sandbox.base, "userdata", "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.providerInstances = {
    ...settings.providerInstances,
    "walk-sign-in": {
      driver: "acpRegistry",
      displayName: "Walk Sign-in",
      enabled: true,
      config: {
        source: "local",
        commandPath: process.execPath,
        commandArgs: [agent, join(sandbox.dir, "walk-sign-in.state")],
      },
    },
  };
  writeFileSync(file, JSON.stringify(settings));
  await walk.restart();
  await page.goto(`${origin}/settings/providers`);
  await look.chooseProvider(page, "Walk Sign-in");
  await page.getByText(/Sign in in provider settings using .Walk account./).first().waitFor({ timeout: 30_000 });
  await look.startSignIn(page, "Sign in", null);
  const refused = "The ACP agent could not complete sign-in. The walk's sign-in server said no.";
  await page.getByText(refused).first().waitFor({ timeout: 30_000 });
  await settle();
  await shoot("acp-sign-in-failed");
  await look.startSignIn(page, "Retry sign-in", null);
  await look.signedIn(page);
  const signOut = accountRow(page).getByRole("button", { name: "Sign out", exact: true });
  await signOut.waitFor({ timeout: 30_000 });
  await settle();
  await shoot("acp-signed-in");
  await signOut.click();
  await page.getByText("This stops running threads that share this sign-in.").waitFor();
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await accountRow(page).getByRole("button", { name: /^(Sign in|Retry sign-in)$/ }).waitFor({ timeout: 30_000 });
  await settle();
  await shoot("acp-signed-out");
  await page.goto(origin);
}

/**
 * The ACP Registry on this computer, and an `npm` that installs its first agent
 * without a network. The server reads the address as it starts.
 */
async function serveRegistry({ sandbox }) {
  const index = JSON.stringify({ version: "1.0.0", agents: REGISTRY_AGENTS });
  const server = createHttpServer((_, answer) => answer.end(index));
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const before = sandbox.env.TALIA_ACP_REGISTRY_URL;
  sandbox.env.TALIA_ACP_REGISTRY_URL = `http://127.0.0.1:${server.address().port}/registry.json`;
  const agent = join(sandbox.dir, "walk-agent.mjs");
  writeFileSync(agent, WALK_AGENT);
  writeFileSync(
    join(sandbox.bin, "npm"),
    `#!/bin/sh
for last; do :; done
case "$1" in
  root) echo "$last/lib/node_modules" ;;
  prefix) echo "$last" ;;
  install)
    mkdir -p "$5/lib/node_modules/walk-agent" "$5/bin"
    echo '{"name":"walk-agent","version":"1.0.0","bin":{"walk-agent":"cli.js"}}' > "$5/lib/node_modules/walk-agent/package.json"
    printf '#!/bin/sh\\nexec "%s" "%s"\\n' '${process.execPath}' '${agent}' > "$5/bin/walk-agent"
    chmod 755 "$5/bin/walk-agent" ;;
esac
`,
    { mode: 0o755 },
  );
  return {
    // The `npm` stays: an agent added from here is still looked for with it.
    close: () => {
      sandbox.env.TALIA_ACP_REGISTRY_URL = before;
      server.closeAllConnections();
      server.close();
    },
  };
}

/**
 * An agent of the ACP Registry is found where a provider is added, installed,
 * added, and answers in a thread. A session it keeps is listed and deleted.
 */
async function registryAgents(walk) {
  const { page, origin, settle, shoot } = walk;
  const registry = await serveRegistry(walk);
  try {
    await walk.restart();
    const before = walk.calls.list.length;
    await page.goto(`${origin}/settings/providers`);
    await page.getByRole("button", { name: "Add provider" }).first().click();
    await page.getByRole("button", { name: "Show more" }).click();
    await page.getByText("Walk Agent").waitFor();
    await page.getByText("Another One").waitFor();
    await page.getByRole("searchbox", { name: "Search ACP Registry" }).fill("walk");
    await page.getByText("Another One").waitFor({ state: "hidden" });
    await settle();
    await shoot("registry-search");
    await page.getByRole("button", { name: "Add Walk Agent" }).click();
    await page.getByRole("button", { name: "Continue to sign-in" }).click();
    await settle();
    await shoot("registry-added");
    await page.keyboard.press("Escape");
    // Its check opens a session and waits a few seconds for commands.
    await page.getByText("Walk Agent").first().waitFor();
    await settle(2_500, 25_000);
    const asked = walk.calls.list
      .slice(before)
      .filter(({ method }) => /AcpRegistry/.test(method));
    assert.ok(asked.length > 1, "the page searches the registry and prepares the agent");
    assert.deepEqual(asked.filter(({ status }) => status !== "ok"), [], "every call is answered");

    await page.goto(origin);
    await newThread(walk);
    const picker = await modelMenu(page);
    await picker.getByRole("button", { name: "Walk Agent", exact: true }).click();
    await picker.getByRole("option", { name: /^Default/ }).first().click();
    await page.keyboard.press("Escape");
    await picker.waitFor({ state: "hidden" });
    await send(page, "Are you there?");
    await said(page, "The registry agent answers.").waitFor({ timeout: 30_000 });
    await settle();
    await shoot("registry-thread");
    await send(page, "Now reach for the server.");
    await said(page, "Through the bridge: true. From the shell: true.").waitFor({ timeout: 30_000 });
    await settle();
    await shoot("registry-tools");

    // A page the agent asks to have opened waits in the provider list.
    await page.context().route("https://sign-in.example.test/**", (route) =>
      route.fulfill({ contentType: "text/html", body: "Signed in." }));
    const thread = page.url();
    await send(page, "Now open your page.");
    // Leaving before the server has taken the message would lose it.
    await page.getByRole("button", { name: "Stop generation" }).waitFor();
    await page.goto(`${origin}/settings/providers`);
    await LOOKS[walk.look].chooseProvider(page, "Walk Agent");
    const go = page.getByText("Continue authentication", { exact: true });
    await go.waitFor({ timeout: 30_000 });
    await page.getByText("Sign in to the walk router", { exact: true }).waitFor();
    await settle();
    await shoot("registry-page-asked");
    const accepting = walk.calls.list.length;
    const [opened] = await Promise.all([page.waitForEvent("popup"), go.click()]);
    await opened.close();
    await go.waitFor({ state: "hidden", timeout: 30_000 });
    const accepted = walk.calls.list
      .slice(accepting)
      .filter(({ method }) => method === "server.acceptAcpRegistryUrlAuth");
    assert.deepEqual(accepted.map(({ status }) => status), ["ok"], "the person continues");
    await page.goto(thread);
    await said(page, "The page was answered with accept.").waitFor({ timeout: 30_000 });

    const listing = walk.calls.list.length;
    await page.goto(`${origin}/settings/providers`);
    await LOOKS[walk.look].chooseProvider(page, "Walk Agent");
    await page.getByRole("button", { name: "List sessions" }).click({ timeout: 30_000 });
    const kept = page.getByText("A talk the agent kept", { exact: true });
    await kept.waitFor({ timeout: 30_000 });
    await settle();
    await shoot("registry-sessions");
    const row = (title) => page
      .locator("div")
      .filter({ has: page.getByText(title, { exact: true }) })
      .filter({ has: page.getByRole("button", { name: "Delete", exact: true }) })
      .last();
    await row("A talk the agent kept").getByRole("button", { name: "Delete", exact: true }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
    await kept.waitFor({ state: "hidden", timeout: 30_000 });
    await row("An older talk").getByRole("button", { name: "Import", exact: true }).click();
    await page.getByRole("button", { name: "Imported", exact: true }).waitFor({ timeout: 30_000 });
    const sessions = walk.calls.list
      .slice(listing)
      .filter(({ method }) => /AcpRegistrySession/.test(method));
    assert.ok(sessions.length >= 2, "the page lists and deletes");
    assert.deepEqual(sessions.filter(({ status }) => status !== "ok"), [], "every call is answered");

    const setting = walk.calls.list.length;
    await page.getByRole("button", { name: "List providers", exact: true }).click();
    const address = page.getByRole("textbox", { name: "walk-router base URL" });
    await address.waitFor({ timeout: 30_000 });
    await address.fill("https://other.example.test/v1");
    await page.getByRole("button", { name: "Save", exact: true }).click();
    await page.getByRole("button", { name: "Saving", exact: true }).waitFor({ state: "hidden", timeout: 30_000 });
    await settle();
    await page.getByRole("button", { name: "Disable", exact: true }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Confirm" }).click();
    await page.getByText("Disabled", { exact: true }).waitFor({ timeout: 30_000 });
    await settle();
    await shoot("registry-providers");
    const providers = walk.calls.list
      .slice(setting)
      .filter(({ method }) => /AcpRegistry(Provider|.*Providers)/.test(method));
    assert.ok(providers.length >= 4, "the page lists, sets and disables");
    assert.deepEqual(providers.filter(({ status }) => status !== "ok"), [], "every call is answered");
    await page.goto(origin);
    // The list is drawn anew while the app loads, and a click into that is lost.
    await settle();
    await page.getByText("An older talk").first().click();
    await said(page, "We decided to keep it.").waitFor({ timeout: 30_000 });
    await settle();
    await shoot("registry-imported");
  } finally {
    registry.close();
  }
}

/** A stand-in for `kiro-cli`: what the status check asks of it, and an agent. */
const WALK_KIRO = `import { createInterface } from "node:readline";
const say = (value) => process.stdout.write(value + "\\n");
const [command] = process.argv.slice(2);
if (command === "--version") say("kiro-cli 2.31.0");
if (command === "whoami") say(JSON.stringify({ accountType: "BuilderId", email: "walk@example.com" }));
if (command === "chat") {
  const models = [{ model_id: "claude-sonnet-5.5", model_name: "Claude Sonnet 5.5" }, { model_id: "claude-opus-5.5", model_name: "Claude Opus 5.5" }];
  say(JSON.stringify({ default_model: "claude-sonnet-5.5", models }));
}
if (command === "acp") {
  const send = (message) => say(JSON.stringify({ jsonrpc: "2.0", ...message }));
  const select = (id, currentValue, values) =>
    ({ id, name: id, type: "select", currentValue, options: values.map((value) => ({ value, name: value })) });
  let autopilot = "on";
  const configOptions = () => [select("autopilot", autopilot, ["on", "off"])];
  let prompt;
  for await (const line of createInterface({ input: process.stdin })) {
    const { id, method, params, result } = JSON.parse(line);
    if (method === "initialize") {
      send({ id, result: { protocolVersion: 1, agentCapabilities: {}, authMethods: [] } });
    } else if (method === "_kiro/config/template") {
      send({ id, result: { configOptions: [] } });
    } else if (method === "session/new") {
      send({ id, result: { sessionId: "kiro-session", configOptions: configOptions() } });
    } else if (method === "session/set_config_option") {
      if (params.configId === "autopilot") autopilot = params.value;
      send({ id, result: { configOptions: configOptions() } });
    } else if (method === "session/prompt") {
      prompt = { id, sessionId: params.sessionId };
      const options = ["allow_once", "allow_always", "reject_once"].map((kind) => ({ optionId: kind, name: kind, kind }));
      const toolCall = { toolCallId: "review-1", title: "Review changes" };
      const _meta = { kiro: { type: "turn_approval", files: ["/walk/reviewed.txt"] } };
      send({ id: "ask-1", method: "session/request_permission", params: { sessionId: params.sessionId, toolCall, options, _meta } });
    } else if (id === "ask-1") {
      const text = autopilot === "off" && result.outcome.optionId === "allow_once"
        ? "Kiro answers, supervised."
        : "Kiro was answered otherwise.";
      const update = { sessionUpdate: "agent_message_chunk", content: { type: "text", text } };
      send({ method: "session/update", params: { sessionId: prompt.sessionId, update } });
      send({ id: prompt.id, result: { stopReason: "end_turn" } });
    } else if (id !== undefined) {
      send({ id, result: {} });
    }
  }
}
`;

/**
 * Kiro is turned on with a binary of its own: the check finds the account and
 * its models, and a supervised thread shows Kiro's review and takes the answer.
 */
async function kiro(walk) {
  const { page, sandbox, origin, settle, shoot } = walk;
  const agent = join(sandbox.dir, "walk-kiro.mjs");
  writeFileSync(agent, WALK_KIRO);
  const program = join(sandbox.bin, "walk-kiro");
  writeFileSync(program, `#!/bin/sh\nexec '${process.execPath}' '${agent}' "$@"\n`, { mode: 0o755 });
  const file = join(sandbox.base, "userdata", "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.providerInstances = {
    ...settings.providerInstances,
    kiro: { driver: "kiro", enabled: true, config: { binaryPath: program } },
  };
  writeFileSync(file, JSON.stringify(settings));
  await walk.restart();
  await page.goto(`${origin}/settings/providers`);
  await LOOKS[walk.look].chooseProvider(page, "Kiro");
  await page.getByText(/walk@example\.com|Authenticated/).first().waitFor({ timeout: 30_000 });
  await settle();
  await shoot("kiro-settings");

  await page.goto(origin);
  await newThread(walk);
  await choose(walk, "Supervised");
  const picker = await modelMenu(page);
  await picker.getByRole("button", { name: "Kiro", exact: true }).click();
  await picker.getByRole("option", { name: /^Claude Sonnet 5\.5/ }).first().click();
  await page.keyboard.press("Escape");
  await picker.waitFor({ state: "hidden" });
  await send(page, "Are you there?");
  const allow = page.getByRole("button", { name: "Allow once", exact: true }).first();
  await allow.waitFor({ timeout: 30_000 });
  await settle(800);
  await shoot("kiro-review");
  await allow.click();
  await said(page, "Kiro answers, supervised.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("kiro-thread");
}

/**
 * fx is turned on with a binary of its own, which is the parity runs' scripted
 * one: the check finds the sign-in and the models, a supervised thread asks
 * before a command, and a thread goes on after its turn is stopped.
 */
async function fx(walk) {
  const { page, sandbox, origin, settle, shoot } = walk;
  const agent = fileURLToPath(new URL("../../../../parity/fake-fx/fx.mjs", import.meta.url));
  const program = join(sandbox.bin, "walk-fx");
  // The stand-in keeps what it was asked in `fx.log` there.
  const kept = `PARITY_SANDBOX='${sandbox.dir}'`;
  writeFileSync(program, `#!/bin/sh\n${kept} exec '${process.execPath}' '${agent}' "$@"\n`, { mode: 0o755 });
  const file = join(sandbox.base, "userdata", "settings.json");
  const settings = JSON.parse(readFileSync(file, "utf8"));
  settings.providerInstances = {
    ...settings.providerInstances,
    fx: { driver: "fx", enabled: true, config: { binaryPath: program } },
  };
  writeFileSync(file, JSON.stringify(settings));
  await walk.restart();
  await page.goto(`${origin}/settings/providers`);
  await LOOKS[walk.look].chooseProvider(page, "fx");
  await page.getByText(/Authenticated|Claude Opus 5\.5/).first().waitFor({ timeout: 30_000 });
  await settle();
  await shoot("fx-settings");

  await page.goto(origin);
  await newThread(walk);
  await choose(walk, "Supervised");
  await page.getByRole("button", { name: /^(Claude|GPT|Gemini|Default)/ }).last().click();
  const picker = page.getByRole("dialog", { name: "Choose model" });
  await picker.getByRole("button", { name: "fx", exact: true }).click();
  // Models stand under the backend they run on; one that is signed out says so.
  await picker.getByText("Signed out. Run `fx login google` on this machine.").waitFor();
  await picker.getByText("Vercel AI Gateway", { exact: true }).click();
  await picker.getByRole("option", { name: /Claude Sonnet 5\.5/ }).first().click();
  await page.keyboard.press("Escape");
  await picker.waitFor({ state: "hidden" });
  await send(page, "PARITY TOOL please");
  const approve = page.getByRole("button", { name: /^(Approve|Allow)/ }).first();
  await approve.waitFor({ timeout: 30_000 });
  await settle(800);
  await shoot("fx-permission");
  await approve.click();
  await said(page, "fx ran it.").waitFor({ timeout: 30_000 });

  await send(page, "PARITY SUB please");
  await said(page, "The subagent read two files.").waitFor({ timeout: 30_000 });
  // A turn is folded once it ends; until then the last fold is the turn before.
  const folds = page.getByRole("button", { name: /^Worked for/ });
  await waitUntil(async () => (await folds.count()) === 2, "the turn with the subagent is over");
  await folds.last().click();
  await said(page, "Two files read.").waitFor();
  await settle();
  await shoot("fx-subagent");

  await send(page, "PARITY HOLD please");
  await said(page, "fx is holding.").waitFor({ timeout: 30_000 });
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("fx-stopped");
  await send(page, "PARITY hello again");
  await said(page, "Hello from fx.").waitFor({ timeout: 30_000 });
  // The process started after the Stop was given the thread's model again.
  await said(page, "It runs anthropic/claude-sonnet-5.5 on gateway.").waitFor();
  await settle();
  await shoot("fx-thread");
  const asked = readFileSync(join(sandbox.dir, "fx.log"), "utf8").split("\n").filter(Boolean).map((line) => JSON.parse(line));
  const written = asked.filter((entry) => entry.method === "session/set_config_option").map((entry) => entry.params);
  assert.ok(written.some((it) => it.configId === "mode" && it.value === "ask"), "Supervised is fx's ask mode");
}

/**
 * A connection to the server that can be cut off as a laptop's is when its lid
 * closes: nothing arrives, nothing says so, and on waking the old sockets are
 * dead.
 */
async function lineTo(port) {
  const sockets = new Set();
  let asleep = false;
  const server = createServer((page) => {
    if (asleep) return page.destroy();
    const talia = connect(port, "127.0.0.1");
    for (const [one, other] of [[page, talia], [talia, page]]) {
      sockets.add(one);
      one.on("error", () => {});
      one.on("close", () => {
        sockets.delete(one);
        other.destroy();
      });
      one.pipe(other);
    }
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  return {
    origin: `http://127.0.0.1:${server.address().port}`,
    sleep() {
      asleep = true;
      for (const socket of sockets) socket.pause();
    },
    wake() {
      for (const socket of sockets) socket.destroy();
      asleep = false;
    },
    close() {
      for (const socket of sockets) socket.destroy();
      server.close();
    },
  };
}

/**
 * The lid is closed while the agent works: the turn goes on without the page,
 * which shows what happened once it is back, without being loaded again.
 */
async function lidClosed(walk) {
  const { page, sandbox, settle, shoot, origin } = walk;
  await newThread(walk);
  await send(page, "Hello before the lid closes");
  await said(page, HELLO).waitFor();
  await page.waitForURL((url) => !url.pathname.startsWith("/draft/"));
  const line = await lineTo(walk.port);
  const away = await walk.open(await page.context().cookies(), line.origin);
  try {
    await away.goto(page.url().replace(origin, line.origin));
    await said(away, HELLO).waitFor();
    await send(away, "PARITY WAIT PARITY WRITE a file while the lid is closed");
    await away.getByRole("button", { name: "Stop generation" }).waitFor();
    await said(page, "while the lid is closed").waitFor();
    line.sleep();
    await away.context().setOffline(true);
    writeFileSync(`${sandbox.env.PARITY_CLAUDE_LOG}.go`, "");
    await said(page, "Wrote parity.txt.").waitFor();
    await settle();
    assert.equal(await said(away, "Wrote parity.txt.").count(), 0, "the page is cut off");
    await shoot("lid-closed", away);
    line.wake();
    await away.context().setOffline(false);
    await said(away, "Wrote parity.txt.").waitFor({ timeout: 60_000 });
    await away.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
    await settle();
    await shoot("lid-open", away);
    assert.deepEqual(await conversation(away), await conversation(page), "both pages show the same");
    // And it can go on from there.
    await send(away, "Are you there after the lid?");
    await said(away, "Are you there after the lid?").waitFor();
    await said(page, "Are you there after the lid?").waitFor();
    await away.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
    await settle();
    await remember(walk, "lid");
  } finally {
    await away.context().close();
    line.close();
  }
}

// ---- an imported home ---------------------------------------------------------

/** A home that was used may go straight to its threads. */
async function enter({ page, origin, token, settle, shoot }) {
  await page.goto(`${origin}/pair#token=${token}`);
  const start = page.getByRole("button", { name: "Start", exact: true });
  const search = page.getByRole("combobox", { name: "Search threads" });
  await start.or(search).first().waitFor();
  await settle();
  if (await start.isVisible()) await start.click();
  await search.waitFor();
  await settle();
  await shoot("imported");
}

/** The long thread is found by its first words and read to its end. */
async function oldThread(walk) {
  const { page, sandbox, settle, shoot } = walk;
  await page.getByRole("combobox", { name: "Search threads" }).fill("password is heron");
  const found = page.getByRole("listbox", { name: "Thread search results" }).getByRole("option");
  await found.first().waitFor();
  await found.first().click();
  await said(page, "The password is heron").waitFor();
  await settle();
  await shoot("old-thread-start");
  await composer(page).click();
  await page.keyboard.press("End");
  await said(page, sandbox.last).waitFor();
  await settle();
  await shoot("old-thread");
  walk.old = page.url();
}

/** The agent goes on with the session it had before the import. */
async function answerOld(walk) {
  const { page, settle, shoot } = walk;
  await send(page, "PARITY RECALL what I told you");
  await said(page, /I recall heron\./).waitFor();
  await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
  await settle();
  await shoot("old-thread-answered");
}

/** That message is taken back again, the files kept. */
async function undoOld(walk) {
  const { page, sandbox, settle, shoot } = walk;
  await page.getByRole("button", { name: "Edit from here" }).last().click();
  const dialog = page.getByRole("alertdialog", { name: "Edit from here?" });
  await dialog.waitFor();
  await dialog.getByRole("button", { name: "Revert and keep changes" }).click();
  await dialog.waitFor({ state: "hidden" });
  await said(page, /I recall heron\./).waitFor({ state: "hidden" });
  await said(page, sandbox.last).waitFor();
  await settle();
  assert.match(await composer(page).innerText(), /PARITY RECALL/, "the prompt is back in the composer");
  await empty(page);
  await shoot("old-thread-undone");
  // As it is for a page that was not up the thread: what is compared later.
  await page.reload();
  await said(page, sandbox.last).waitFor();
  await settle();
  assert.equal(await said(page, "PARITY RECALL").count(), 0, "it is gone for a page loaded again");
  await remember(walk, "old");
}

/**
 * In a worktree that came with the import T3 Code may be working too: no files
 * are restored there, the page says why, and the message can be taken back
 * without them.
 */
async function undoInOldWorktree(walk) {
  const { page, sandbox, settle, shoot } = walk;
  await page.goto(walk.old.replace("parity-long", "parity-tree"));
  await composer(page).waitFor();
  await settle();
  // The page counts the time of the old turn anew once there is a later one.
  const told = async () => (await conversation(page)).filter((line) => !line.startsWith("Worked for "));
  const before = await told();
  const folder = join(sandbox.dir, "base", "worktrees", "project", "tree");
  rmSync(join(folder, "parity.txt"));
  await send(page, "PARITY WRITE a file to take back");
  // The turn from before the import said it too.
  await page.getByRole("region", { name: "Conversation" }).getByText("Wrote parity.txt.").nth(1).waitFor();
  await page.getByRole("button", { name: "Stop generation" }).waitFor({ state: "hidden" });
  await settle();
  const written = await told();
  assert.notDeepEqual(written, before, "the turn is there");
  assert.equal(readFileSync(join(folder, "parity.txt"), "utf8"), "parity\n", "the agent wrote the file");
  // What an agent of T3 Code did there meanwhile.
  const theirs = join(folder, "theirs.txt");
  writeFileSync(theirs, "of T3 Code\n");

  const takeBack = async (button) => {
    await page.getByRole("button", { name: "Edit from here" }).last().click();
    const dialog = page.getByRole("alertdialog", { name: "Edit from here?" });
    await dialog.getByRole("button", { name: button }).click();
    await dialog.waitFor({ state: "hidden" });
  };
  await takeBack("Revert files too");
  const why = page.getByText(/File restore requires an isolated worktree/).first();
  await why.waitFor();
  await settle();
  await shoot("old-worktree-refused");
  assert.deepEqual(await told(), written, "the conversation stays");
  assert.equal(readFileSync(theirs, "utf8"), "of T3 Code\n", "the newer file is still there");

  await takeBack("Revert and keep changes");
  await why.waitFor({ state: "hidden" });
  await page.waitForFunction(() => /PARITY WRITE a file to take back/.test(document.querySelector('[contenteditable="true"]')?.textContent ?? ""));
  await settle();
  await empty(page);
  assert.deepEqual(await told(), before, "the conversation is as it was");
  assert.equal(readFileSync(theirs, "utf8"), "of T3 Code\n", "the newer file is still there");
  assert.equal(readFileSync(join(folder, "parity.txt"), "utf8"), "parity\n", "and the agent's");
  await shoot("old-worktree-undone");
  rmSync(theirs);
}

/** A project with no remote is published to GitHub from the git menu, and pushed there. */
async function publishProject(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const github = join(sandbox.dir, "github-publish");
  mkdirSync(github);
  const bare = join(github, "published.git");
  git("init", "-q", "--bare", bare);
  const socket = join(github, "api.sock");
  writeSignedInGh(sandbox.bin, socket);
  // The push over SSH goes into the bare repository.
  const ssh = `#!/bin/sh\nfor last; do :; done\nexec \${last%% *} '${bare}'\n`;
  writeFileSync(join(sandbox.bin, "ssh"), ssh, { mode: 0o755 });
  for (const remote of git("remote").split("\n").filter(Boolean)) git("remote", "remove", remote);
  // What a step before wrote and left would still be there to commit at the end.
  git("reset", "-q", "--hard");
  git("clean", "-qfd");
  const fake = await servePage(socket, publishing);
  try {
    // Upstream asks `gh` for its socket once, as it starts.
    await walk.restart();
    await page.reload();
    await composer(page).waitFor();
    await newThread(walk);
    await send(page, "A project to publish");
    await said(page, HELLO).waitFor();
    await settle();
    await LOOKS[walk.look].showGitActions(page);
    await page.getByRole("button", { name: "Git action options" }).click();
    await page.getByRole("menuitem", { name: /^Publish repository/ }).click();
    const dialog = page.getByRole("dialog");
    // GitHub is offered once the server has found `gh` signed in.
    await LOOKS[walk.look].publishTo(dialog, PUBLISH.repository);
    await settle();
    await shoot("publish-repository");
    // The redesigned button says its shortcut too.
    await dialog.getByRole("button", { name: /^Publish/ }).click();
    await dialog.getByText("Repository published", { exact: true }).waitFor();
    await settle();
    await shoot("repository-published");
    await dialog.getByRole("button", { name: "Done", exact: true }).click();
    await dialog.waitFor({ state: "hidden" });
    const branch = git("branch", "--show-current").trim();
    assert.equal(git("remote", "get-url", "origin").trim(), `git@github.com:${PUBLISH.repository}.git`);
    assert.equal(git("rev-parse", `origin/${branch}`), git("rev-parse", "HEAD"), "pushed");
    assert.ok(fake.asked.includes("POST /user/repos"), "the repository is made at GitHub");
    // Everything is pushed to the new remote.
    await LOOKS[walk.look].nothingToOffer(page);
    const failed = walk.calls.list
      .filter(({ method }) => method.startsWith("sourceControl."))
      .filter(({ status }) => status === "FAILS" || status === "missing")
      .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
    assert.deepEqual(failed, [], "every call about source control is answered");
  } finally {
    fake.close();
    for (const remote of git("remote").split("\n").filter(Boolean)) git("remote", "remove", remote);
  }
}

/** A change is committed, pushed and proposed from the git menu, and the thread shows the pull request. */
async function pullRequest(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  // The thread's row in the sidebar and its card both lead to the pull request.
  const linked = async () => {
    const row = page.getByRole("link", { name: /^PR #10,/ });
    await row.waitFor();
    assert.equal(await row.getAttribute("href"), "https://github.com/acme/walk/pull/10", "the link of the row");
    await page.getByRole("button", { name: "Pull request #10" }).waitFor();
  };
  // A GitHub of our own: a bare repository behind a stand-in for `ssh`, and
  // `gh`, which leads the server to an API on a socket.
  const github = join(sandbox.dir, "github");
  mkdirSync(github);
  const bare = join(github, "walk.git");
  git("init", "-q", "--bare", bare);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  // On the PATH rather than in `core.sshCommand`: the server's background fetch
  // does not take the repository's own, and must not leave the machine either.
  const ssh = `#!/bin/sh\nfor last; do :; done\nexec \${last%% *} '${bare}'\n`;
  writeFileSync(join(sandbox.bin, "ssh"), ssh, { mode: 0o755 });
  // A step before may have given the project a remote of its own.
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", "git@github.com:acme/walk.git");
  git("push", "-q", "origin", "HEAD:main");
  git("remote", "set-head", "origin", "main");
  git("switch", "-q", "-c", "walk-pull-request");
  const close = await serveGitHub(socket, github);
  try {
    writeFileSync(join(sandbox.project, "proposed.txt"), "proposed\n");
    // Upstream asks `gh` for its socket once, as it starts.
    await walk.restart();
    await page.reload();
    await composer(page).waitFor();
    await newThread(walk);
    await send(page, "A change to propose");
    await said(page, HELLO).waitFor();
    await settle();
    await LOOKS[walk.look].showGitActions(page);
    await LOOKS[walk.look].propose(page);
    await linked();
    await shoot("pull-request-linked");
    const { pulls } = JSON.parse(readFileSync(join(github, "github.json"), "utf8"));
    assert.deepEqual(
      pulls.map(({ repo, head, base, title }) => ({ repo, head, base, title })),
      [{ repo: "acme/walk", head: "walk-pull-request", base: "main", title: "Parity title" }],
      "the pull request at GitHub",
    );
    assert.equal(git("rev-parse", "origin/walk-pull-request"), git("rev-parse", "HEAD"), "pushed");
    await page.reload();
    await composer(page).waitFor();
    await linked();
    await shoot("pull-request-after-reload");

    // An agent proposes another branch with the server's own tool.
    git("switch", "-q", "-c", "walk-agent-pull-request");
    git("commit", "-q", "--allow-empty", "-m", "By the agent");
    await newThread(walk);
    await send(page, `PARITY CALL pull_request_create ${JSON.stringify({ title: "The agent's", body: "Why.", base: "main" })}`);
    await page.getByRole("button", { name: "Pull request #11" }).waitFor();
    await settle();
    await shoot("pull-request-of-the-agent");
    const { pulls: both } = JSON.parse(readFileSync(join(github, "github.json"), "utf8"));
    assert.deepEqual(
      both.slice(1).map(({ repo, head, base, title }) => ({ repo, head, base, title })),
      [{ repo: "acme/walk", head: "walk-agent-pull-request", base: "main", title: "The agent's" }],
      "the agent's pull request at GitHub",
    );
    assert.equal(git("rev-parse", "origin/walk-agent-pull-request"), git("rev-parse", "HEAD"), "pushed");
    // The checkout is free again.
    await send(page, "And now?");
    await said(page, HELLO).waitFor();
  } finally {
    close();
  }
}

/** On GitLab the git menu proposes a merge request, which `glab` opens. */
async function mergeRequest(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const log = join(sandbox.dir, "glab-mr.log");
  const bare = join(sandbox.dir, "gitlab-app.git");
  git("init", "-q", "--bare", bare);
  writeMergeGlab(sandbox.bin, log);
  const ssh = `#!/bin/sh\nfor last; do :; done\nexec \${last%% *} '${bare}'\n`;
  writeFileSync(join(sandbox.bin, "ssh"), ssh, { mode: 0o755 });
  for (const remote of git("remote").split("\n").filter(Boolean)) git("remote", "remove", remote);
  git("remote", "add", "origin", MERGE.remote);
  git("push", "-q", "origin", "HEAD:main");
  git("remote", "set-head", "origin", "main");
  git("switch", "-q", "-c", MERGE.branch);
  try {
    writeFileSync(join(sandbox.project, "merged.txt"), "merged\n");
    // The server reads where the repository is from as it starts.
    await walk.restart();
    await page.reload();
    await composer(page).waitFor();
    await newThread(walk);
    await send(page, "A change to merge");
    await said(page, HELLO).waitFor();
    await settle();
    await LOOKS[walk.look].showGitActions(page);
    await LOOKS[walk.look].propose(page, "MR");
    await page.getByRole("button", { name: `Merge request !${MERGE.number}` }).or(
      page.getByRole("button", { name: `Merge request #${MERGE.number}` }),
    ).waitFor();
    await shoot("merge-request-linked");
    assert.ok(mergeRuns(log).includes(MERGE.posted), `the merge request is posted:\n${mergeRuns(log).join("\n")}`);
    assert.equal(git("rev-parse", `origin/${MERGE.branch}`), git("rev-parse", "HEAD"), "pushed");
  } finally {
    git("switch", "-q", "main");
    git("remote", "remove", "origin");
    rmSync(join(sandbox.bin, "glab"));
  }
}

/**
 * The one call of this walk that may fail: the app asks about the requests that
 * threads of earlier steps are linked to. This GitHub does not have `acme/walk`,
 * and the `glab` of the merge request step, which only opens one, is gone again.
 */
const unreadable = ({ method, status, payload }) =>
  status === "FAILS" &&
  method === "pullRequests.detail" &&
  [`github.com/acme/walk`, `gitlab.com/acme/group/app`].includes(`${payload.host}/${payload.repository}`);

/** The pull requests page lists, opens and comments, and every call it makes is answered. */
async function pullRequestsPage(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const github = join(sandbox.dir, "github-page");
  mkdirSync(github);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  // Nothing may leave the machine once the project names a repository on GitHub.
  writeNoSsh(sandbox.bin);
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", "git@github.com:Acme/App.git");
  const fake = await servePage(socket);
  try {
    // Upstream asks `gh` for its socket once, as it starts.
    await walk.restart();
    await page.goto(`${origin}/pull-requests`);
    await page.getByText(PAGE.row, { exact: true }).first().waitFor();
    await settle();
    await shoot("pull-requests-list");
    await page.getByText(PAGE.row, { exact: true }).first().click();
    await page.getByText(PAGE.title, { exact: true }).first().waitFor();
    await page.getByText(PAGE.remark, { exact: true }).first().waitFor();
    await settle();
    await shoot("pull-request-conversation");
    const tab = (name) => page.getByRole("tab", { name }).or(page.getByRole("button", { name, exact: true })).first();
    await tab("Code").click();
    await page.getByText("0 / 3", { exact: true }).waitFor();
    await settle();
    await shoot("pull-request-code");
    await page.getByRole("checkbox").first().click();
    await waitUntil(() => fake.asked.includes("SetFileViewed"), "the tick reaches GitHub");
    await page.getByText("1 / 3", { exact: true }).waitFor();
    await tab("Summary").click();
    // The two looks name the button that opens the checks differently.
    await page.getByRole("button", { name: /^Checks:|1 of 8 failing/ }).first().click();
    await page.getByText(PAGE.check, { exact: true }).first().waitFor();
    await settle();
    await shoot("pull-request-checks");
    await page.getByRole("button", { name: "Comment on pull request" }).click();
    await page.getByPlaceholder("Leave a comment").fill("A remark from the walk");
    // The other button of this name chooses what the box writes.
    await page.getByRole("button", { name: "Comment", exact: true }).last().click();
    await waitUntil(() => fake.asked.includes("AddComment"), "the comment reaches GitHub");
    await settle();
    await shoot("pull-request-commented");
    assert.ok(fake.asked.includes("PullRequestCore"), "the pull request is read from GitHub");
    const calls = walk.calls.list
      .filter(({ method, status }) => method.startsWith("pullRequests.") && (status === "FAILS" || status === "missing"))
      .filter((call) => !unreadable(call))
      .map(({ method, status, payload, detail }) => `${status} ${method} ${payload.repository}#${payload.number} ${detail}`);
    assert.deepEqual(calls, [], "every call of the page is answered");
  } finally {
    fake.close();
  }
}

/**
 * A pull request on Bitbucket: the list and the page read it from Bitbucket's
 * API, and it is commented on, approved and merged there from the page.
 */
async function bitbucketPullRequest(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const fake = await serveBitbucket();
  writeNoSsh(sandbox.bin);
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", BITBUCKET.remote);
  // Read as the server starts, by upstream's too.
  sandbox.env.T3CODE_BITBUCKET_API_BASE_URL = fake.url;
  sandbox.env.T3CODE_BITBUCKET_ACCESS_TOKEN = BITBUCKET.token;
  try {
    await walk.restart();
    const from = walk.calls.list.length;
    await page.goto(`${origin}/pull-requests`);
    await page.getByText(BITBUCKET.row, { exact: true }).first().click();
    await page.getByText(BITBUCKET.body, { exact: true }).first().waitFor();
    await page.getByText(BITBUCKET.remark, { exact: true }).first().waitFor();
    await settle();
    await shoot("bitbucket-pull-request");
    await page.getByRole("button", { name: "Comment on pull request" }).click();
    await page.getByPlaceholder("Leave a comment").fill(BITBUCKET.said);
    // The other button of this name chooses what the box writes.
    await page.getByRole("button", { name: "Comment", exact: true }).last().click();
    await waitUntil(() => fake.writes.includes("POST /comments"), "the comment reaches Bitbucket");
    await page.getByText(BITBUCKET.said, { exact: true }).first().waitFor();
    await LOOKS[walk.look].approve(page);
    await waitUntil(() => fake.writes.includes("POST /approve"), "the approval reaches Bitbucket");
    await settle();
    await shoot("bitbucket-approved");
    // Bitbucket keeps no ticks: this server does, and nothing is sent there.
    await page.getByRole("tab", { name: "Code" }).or(page.getByRole("button", { name: "Code", exact: true })).first().click();
    await page.getByText("0 / 1", { exact: true }).waitFor();
    await page.getByRole("checkbox").first().click();
    await page.getByText("1 / 1", { exact: true }).waitFor();
    await waitUntil(
      () => walk.calls.list.slice(from).some(({ method, status }) => method === "pullRequests.setFilesViewed" && status === "ok"),
      "the tick is kept",
    );
    await settle();
    await shoot("bitbucket-file-viewed");
    await page.getByRole("tab", { name: "Summary" }).or(page.getByRole("button", { name: "Summary", exact: true })).first().click();
    // A merge is asked about before it is done.
    await page.getByRole("button", { name: /^(Merge|Squash and merge)$/ }).first().click();
    await page.getByRole("button", { name: "Confirm merge?" }).first().click();
    await waitUntil(() => fake.writes.includes("POST /merge"), "the merge reaches Bitbucket");
    await page.getByText("Merged", { exact: true }).first().waitFor();
    await settle();
    await shoot("bitbucket-merged");
    assert.deepEqual(fake.writes, ["POST /comments", "POST /approve", "POST /merge"], "each change is sent once");
    const refused = walk.calls.list
      .slice(from)
      .filter(({ method, status }) => method.startsWith("pullRequests.") && (status === "FAILS" || status === "missing"))
      .filter(({ payload }) => payload.host === undefined || payload.host === "bitbucket.org")
      .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
    assert.deepEqual(refused, [], "every call of the page is answered");
    // Back among the threads, where a step that follows starts.
    await page.keyboard.press("Escape");
    await newThread(walk);
  } finally {
    delete sandbox.env.T3CODE_BITBUCKET_API_BASE_URL;
    delete sandbox.env.T3CODE_BITBUCKET_ACCESS_TOKEN;
    git("remote", "remove", "origin");
    fake.close();
  }
}

/**
 * A review guide: asked for on the pull request's page, written by the agent
 * from a checkout of the pull request's head, and shown stop by stop.
 */
async function reviewGuide(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, env: sandbox.env, encoding: "utf8" }).trim();
  const project = (...args) => git(sandbox.project, ...args);
  const github = join(sandbox.dir, "github-guide");
  mkdirSync(github);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  // GitHub's repository is a folder here, which `ssh` serves.
  const bare = join(github, "app.git");
  git(github, "init", "-q", "--bare", "-b", "main", bare);
  project("push", "-q", bare, "HEAD:refs/heads/main");
  // Somebody's pull request 7, kept as GitHub keeps one.
  const author = join(github, "author");
  git(github, "clone", "-q", bare, author);
  mkdirSync(join(author, "greeting"));
  writeFileSync(join(author, "greeting", "hello.txt"), "Good morning\nGood evening\nGood night\n");
  writeFileSync(join(author, "greeting", "readme.md"), "Who is greeted, and when.\n");
  git(author, "add", "greeting");
  git(author, "-c", "user.name=Walk", "-c", "user.email=walk@localhost", "commit", "-q", "-m", "Greet");
  git(author, "push", "-q", "origin", "HEAD:refs/pull/7/head", "HEAD:refs/heads/feature/one");
  const head = git(author, "rev-parse", "HEAD");
  const diff = `${git(author, "diff", "origin/main...HEAD")}\n`;
  writeFileSync(join(sandbox.bin, "ssh"), `#!/bin/sh\nfor last; do :; done\nexec \${last%% *} '${bare}'\n`, { mode: 0o755 });
  if (project("remote").includes("origin")) project("remote", "remove", "origin");
  project("remote", "add", "origin", "git@github.com:Acme/App.git");
  const core = replies("detail", "an open one with checks, reviewers and labels").get("PullRequestCore");
  const ofHead = JSON.parse(JSON.stringify(core).replaceAll("1".repeat(40), head));
  const fake = await servePage(socket, (name, body, { accept }) => {
    if (name === "PullRequestCore") return ofHead;
    if (name === "GET /repos/Acme/App/pulls/7" && accept.includes("diff")) return diff;
  });
  const switched = page.getByRole("switch", { name: "Review guides" });
  const enable = async (on) => {
    await page.goto(`${origin}/settings/source-control`);
    await switched.click();
    await switched.and(page.locator(`[aria-checked="${on}"]`)).waitFor();
    await settle();
  };
  const openGuide = async () => {
    await page.goto(`${origin}/pull-requests`);
    await page.getByText(PAGE.row, { exact: true }).first().click();
    await page.getByText(PAGE.title, { exact: true }).first().waitFor();
    await page.getByRole("tab", { name: "Guide" }).or(page.getByRole("button", { name: "Guide", exact: true })).first().click();
  };
  // A narrow panel holds the list of stops hidden, with the same words.
  const seen = (text) => page.getByText(text).filter({ visible: true }).first().waitFor();
  const shown = async () => {
    await seen("Parity: where to start");
    await seen("Parity: the call to make");
    // The excerpt, cut from the diff the page reads of GitHub.
    await seen("Good evening");
    await seen("Parity: why this way?");
    await settle();
  };
  try {
    // Upstream asks `gh` for its socket once, as it starts.
    await walk.restart();
    await enable(true);
    const worktrees = project("worktree", "list");
    await openGuide();
    await page.getByText("No review guide yet", { exact: true }).waitFor();
    await shoot("review-guide-none");
    await page.getByRole("button", { name: "Write guide", exact: true }).first().click();
    await shown();
    await shoot("review-guide");
    assert.equal(project("worktree", "list"), worktrees, "the checkout made for the agent is gone");
    assert.equal(project("for-each-ref", "refs/t3/review-guide"), "", "and so is the ref");
    // It is kept: a server started again still shows it.
    await walk.restart();
    await openGuide();
    await shown();
    const calls = walk.calls.list
      .filter(({ method, status }) => /eviewGuide$/.test(method) && (status === "FAILS" || status === "missing"))
      .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
    assert.deepEqual(calls, [], "every call about the guide is answered");
    await enable(false);
    // Back among the threads, where a step that follows starts: the settings
    // cover the list of them.
    await page.goto(origin);
    await settle();
  } finally {
    fake.close();
    writeNoSsh(sandbox.bin);
    project("remote", "remove", "origin");
  }
}

/**
 * The issues of a project on GitHub: the list, one issue, a comment on it, and
 * a thread linked to it from there.
 */
async function issuesPage(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const github = join(sandbox.dir, "github-issues");
  mkdirSync(github);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  writeNoSsh(sandbox.bin);
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", "git@github.com:Acme/App.git");
  const fake = await servePage(socket, issues);
  try {
    // Upstream asks `gh` for its socket once, as it starts.
    await walk.restart();
    await page.goto(`${origin}/issues`);
    await page.getByText(ISSUES.row, { exact: true }).first().waitFor();
    await settle();
    await shoot("issues-list");
    await page.getByText(ISSUES.row, { exact: true }).first().click();
    await page.getByText(ISSUES.remark, { exact: true }).first().waitFor();
    await settle();
    await shoot("issue");
    await LOOKS[walk.look].openIssueComment(page);
    await page.getByPlaceholder("Leave a comment").fill(ISSUES.said);
    await page.getByRole("button", { name: "Comment", exact: true }).last().click();
    await waitUntil(() => fake.asked.includes("POST /repos/Acme/App/issues/7/comments"), "the comment reaches GitHub");
    await page.getByRole("button", { name: "Link to thread" }).click();
    await page.getByRole("dialog").getByRole("option").first().click();
    await page.getByRole("button", { name: "Linked from 1 thread" }).waitFor();
    await settle();
    await shoot("issue-linked");
    // Unlinked again, from beside the thread: the app reads a linked issue
    // wherever it shows the thread, and this GitHub closes with the step.
    const linked = /^Issue #7:/;
    await page.getByLabel(linked).first().hover();
    await page.getByRole("link", { name: linked }).first().click();
    await page.getByRole("button", { name: "Unlink from thread" }).click();
    await page.getByRole("button", { name: "Link to thread" }).waitFor();
    await page.getByLabel(linked).first().waitFor({ state: "hidden" });
    await settle();
    await shoot("issue-unlinked");
    await LOOKS[walk.look].closePanel(page);
    const calls = walk.calls.list
      .filter(({ method, status }) => method.startsWith("issues.") && (status === "FAILS" || status === "missing"))
      .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
    assert.deepEqual(calls, [], "every call of the page is answered");
    // Away from the page: after a later restart it would be read again.
    await page.goto(origin);
  } finally {
    fake.close();
  }
}

/**
 * The issues of a project on GitLab, over `glab`: the list, one issue and a
 * comment on it.
 */
async function gitlabIssues(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const log = join(sandbox.dir, "glab.log");
  writeGlab(sandbox.bin, log);
  writeNoSsh(sandbox.bin);
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", GITLAB.remote);
  try {
    // The server reads where the repository is from as it starts.
    await walk.restart();
    const before = walk.calls.list.length;
    await page.goto(`${origin}/issues`);
    await page.getByText(GITLAB.row, { exact: true }).first().waitFor();
    await settle();
    await shoot("gitlab-issues");
    await page.getByText(GITLAB.row, { exact: true }).first().click();
    await page.getByText(GITLAB.body, { exact: true }).first().waitFor();
    await page.getByText(GITLAB.remark, { exact: true }).first().waitFor();
    await settle();
    await shoot("gitlab-issue");
    await LOOKS[walk.look].openIssueComment(page);
    await page.getByPlaceholder("Leave a comment").fill(GITLAB.said);
    await page.getByRole("button", { name: "Comment", exact: true }).last().click();
    const posted = "POST projects/acme%2Fgroup%2Fapp/issues/7/notes";
    await waitUntil(() => glabRuns(log).includes(posted), "the comment reaches GitLab");
    await settle();
    // Linked to a thread, beside which the app reads the issue's state with the
    // small GitLab call (`gitLabIssueSummaries`), then unlinked again.
    const mark = walk.calls.list.length;
    await page.getByRole("button", { name: "Link to thread" }).click();
    await page.getByRole("dialog").getByRole("option").first().click();
    await page.getByRole("button", { name: "Linked from 1 thread" }).waitFor();
    const summaries = () => walk.calls.list.slice(mark).filter((call) => call.method === "issues.summaries");
    await waitUntil(() => summaries().some((call) => call.status === "ok"), "the linked issue's state is read");
    await settle();
    await shoot("gitlab-issue-linked");
    const linked = /^Issue #7:/;
    await page.getByLabel(linked).first().hover();
    await page.getByRole("link", { name: linked }).first().click();
    await page.getByRole("button", { name: "Unlink from thread" }).click();
    await page.getByRole("button", { name: "Link to thread" }).waitFor();
    await page.getByLabel(linked).first().waitFor({ state: "hidden" });
    await settle();
    // The page may read again the GitHub issue that the step before left open,
    // which this repository no longer has.
    const failed = walk.calls.list
      .slice(before)
      .filter(({ method, payload }) => method !== "issues.detail" || payload.tracker !== "github")
      .filter(({ method, status }) => method.startsWith("issues.") && (status === "FAILS" || status === "missing"))
      .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
    assert.deepEqual(failed, [], "every call of the page is answered");
    // The redesigned app keeps an open issue as a tab, and away from the page:
    // after a later restart it would be read again.
    await LOOKS[walk.look].closePanel(page);
    await page.goto(origin);
  } finally {
    git("remote", "remove", "origin");
    rmSync(join(sandbox.bin, "glab"));
  }
}

/**
 * The issues of a project on Forgejo, over `gt`: the list, one issue and a
 * comment on it.
 */
async function forgejoIssues(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const log = join(sandbox.dir, "gt.log");
  writeGt(sandbox.bin, log);
  writeNoSsh(sandbox.bin);
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", FORGEJO.remote);
  try {
    // The server reads where the repository is from as it starts.
    await walk.restart();
    const before = walk.calls.list.length;
    await page.goto(`${origin}/issues`);
    await page.getByText(FORGEJO.row, { exact: true }).first().waitFor();
    await settle();
    await shoot("forgejo-issues");
    await page.getByText(FORGEJO.row, { exact: true }).first().click();
    await page.getByText(FORGEJO.body, { exact: true }).first().waitFor();
    await page.getByText(FORGEJO.remark, { exact: true }).first().waitFor();
    await settle();
    await shoot("forgejo-issue");
    await LOOKS[walk.look].openIssueComment(page);
    await page.getByPlaceholder("Leave a comment").fill(FORGEJO.said);
    await page.getByRole("button", { name: "Comment", exact: true }).last().click();
    const posted = "POST repos/acme/app/issues/7/comments";
    await waitUntil(() => gtRuns(log).includes(posted), "the comment reaches Forgejo");
    await settle();
    // The page may read again the issue of another host that a step before
    // left open, which this repository no longer has.
    const failed = walk.calls.list
      .slice(before)
      .filter(({ method, payload }) => method !== "issues.detail" || !["github", "gitlab"].includes(payload.tracker))
      .filter(({ method, status }) => method.startsWith("issues.") && (status === "FAILS" || status === "missing"))
      .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
    assert.deepEqual(failed, [], "every call of the page is answered");
    // As after GitLab: an open issue is left closed, and the page with it.
    await LOOKS[walk.look].closePanel(page);
    await page.goto(origin);
  } finally {
    git("remote", "remove", "origin");
    rmSync(join(sandbox.bin, "gt"));
  }
}

/**
 * The issues of a project on GitCafe and then on TanStack Source, whose hosts a
 * proxy stands for: GitCafe's are read; TanStack Source's are also commented on
 * and closed. Their logins are what `cafe` and `src` hand out.
 */
async function hostedIssues(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const unbind = () => git("remote").includes("origin") && git("remote", "remove", "origin");
  const hosted = await serveHosted(sandbox.dir, sandbox.bin);
  writeNoSsh(sandbox.bin);
  Object.assign(sandbox.env, hosted.env);
  try {
    for (const [forge, tracker] of [[GITCAFE, "gitcafe"], [TANSTACK, "tanstack-source"]]) {
      unbind();
      git("remote", "add", "origin", forge.remote);
      // The server reads where the repository is from as it starts.
      await walk.restart();
      const before = walk.calls.list.length;
      await page.goto(`${origin}/issues`);
      await page.getByText(forge.row, { exact: true }).first().waitFor();
      await settle();
      await shoot(`${tracker}-issues`);
      await page.getByText(forge.row, { exact: true }).first().click();
      await page.getByText(forge.body, { exact: true }).first().waitFor();
      await page.getByText(forge.remark, { exact: true }).first().waitFor();
      await settle();
      await shoot(`${tracker}-issue`);
      if (forge === TANSTACK) {
        await LOOKS[walk.look].openIssueComment(page);
        await page.getByPlaceholder("Leave a comment").fill(TANSTACK.said);
        await page.getByRole("button", { name: "Comment", exact: true }).last().click();
        await page.getByText(TANSTACK.said, { exact: true }).first().waitFor();
        await LOOKS[walk.look].closeIssue(page);
        await settle();
        await shoot("tanstack-source-issue-closed");
        const sent = hosted.asked.filter((line) => !line.startsWith("GET "));
        const at = "source.tanstack.com /api/v1/repos/acme/app/issues/9";
        assert.deepEqual(sent, [`POST ${at}/comments`, `PATCH ${at}`]);
      }
      // The page may read again the issue of another host that a step before
      // left open, which this repository no longer has.
      const failed = walk.calls.list
        .slice(before)
        .filter(({ method, payload }) => method !== "issues.detail" || payload.tracker === tracker)
        .filter(({ method, status }) => method.startsWith("issues.") && (status === "FAILS" || status === "missing"))
        .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
      assert.deepEqual(failed, [], "every call of the page is answered");
      await LOOKS[walk.look].closePanel(page);
      await page.goto(origin);
    }
    for (const program of ["cafe ", "src "]) {
      assert.ok(hosted.runs().some((run) => run.startsWith(program)), `${program}was asked for a token`);
    }
    assert.ok(!readFileSync(sandbox.serverLog, "utf8").includes("walk-token"), "the token is in the log");
  } finally {
    unbind();
    for (const name of Object.keys(hosted.env)) delete sandbox.env[name];
    for (const program of ["cafe", "src"]) rmSync(join(sandbox.bin, program), { force: true });
    hosted.close();
    await walk.restart();
    await page.goto(origin);
  }
}

/**
 * Linear: a key is entered in the settings, the project is bound to a team, its
 * issues list on the issues page, and the key is taken away again.
 */
async function issueTrackers(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const fake = await serveLinear();
  // Read as the server starts, by upstream's too.
  sandbox.env.T3CODE_LINEAR_API_URL = fake.url;
  const secret = join(sandbox.base, "userdata", "secrets", "issue-tracker-bGluZWFy-token.bin");
  try {
    await walk.restart();
    const before = walk.calls.list.length;
    await page.goto(`${origin}/settings/source-control`);
    const details = page.getByRole("button", { name: "Toggle Linear details" });
    await details.click();
    await page.getByRole("button", { name: "Toggle Jira details" }).waitFor();
    const key = page.getByLabel("Personal API key");
    await key.fill(LINEAR.wrongKey);
    await key.press("Enter");
    const refused = page.locator("span[role=alert]");
    await refused.waitFor();
    assert.ok(!(await refused.innerText()).includes(LINEAR.wrongKey), "the key is not shown");
    assert.ok(!existsSync(secret), "a refused key is not kept");
    await settle();
    await shoot("linear-refused");
    await key.fill(LINEAR.key);
    await key.press("Enter");
    const disconnect = page.getByRole("button", { name: "Disconnect Linear" });
    await disconnect.waitFor();
    assert.equal(statSync(secret).mode & 0o777, 0o600, "only the owner reads the key");
    await page.getByLabel(/^Linear team for /).first().click();
    await page.getByRole("option", { name: LINEAR.team }).click();
    await page.keyboard.press("Escape");
    await waitUntil(
      () => walk.calls.list.some((call) => call.method === "issueTrackers.bindProject" && call.status === "ok"),
      "the project is bound",
    );
    await settle();
    await shoot("linear-connected");
    // As `talia import` leaves it: the project is bound and the key is not there.
    rmSync(secret);
    await page.reload();
    await details.click();
    await page.getByText("Not connected. Add your personal API key to list its issues.", { exact: true }).waitFor();
    assert.equal(await disconnect.count(), 0, "signed out, so nothing to disconnect");
    await settle();
    await shoot("linear-signed-out");
    await key.fill(LINEAR.key);
    await key.press("Enter");
    await disconnect.waitFor();
    // No project is picked again: the issues are there by the binding that stayed.
    await page.goto(`${origin}/issues`);
    await page.getByText(LINEAR.row, { exact: true }).first().waitFor();
    await settle();
    await shoot("linear-issues");
    await page.getByText(LINEAR.row, { exact: true }).first().click();
    await page.getByText(LINEAR.body, { exact: true }).first().waitFor();
    await settle();
    await shoot("linear-issue");
    await LOOKS[walk.look].openIssueComment(page);
    await page.getByPlaceholder("Leave a comment").fill(LINEAR.said);
    await page.getByRole("button", { name: "Comment", exact: true }).last().click();
    await waitUntil(() => fake.asked.includes("T3CommentCreate"), "the comment reaches Linear");
    await settle();
    // An open issue is read again and again, also after the key is gone.
    await LOOKS[walk.look].closePanel(page);
    await page.goto(`${origin}/settings/source-control`);
    await details.click();
    await disconnect.click();
    await disconnect.waitFor({ state: "hidden" });
    await waitUntil(() => !existsSync(secret), "the key is removed");
    await settle();
    await shoot("linear-disconnected");
    const mine = walk.calls.list.slice(before).filter(({ method }) => /^issue(s|Trackers)\./.test(method));
    const failed = mine.filter(({ status }) => status === "FAILS" || status === "missing");
    assert.deepEqual(
      failed.map(({ method, status }) => `${status} ${method}`),
      ["FAILS issueTrackers.connect"],
      "only the wrong key is refused",
    );
    const said = JSON.stringify(mine.map(({ detail, answer, first }) => [detail, answer, first]));
    assert.ok(!said.includes(LINEAR.key) && !said.includes(LINEAR.wrongKey), "no answer holds a key");
    const log = readFileSync(sandbox.serverLog, "utf8");
    assert.ok(!log.includes(LINEAR.key) && !log.includes(LINEAR.wrongKey), "nor does the log");
    await page.goto(origin);
  } finally {
    delete sandbox.env.T3CODE_LINEAR_API_URL;
    fake.close();
  }
}

/** The subagent Claude starts works until its Stop is clicked, and the turn goes on. */
async function stoppedSubagent(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "PARITY AGENT, PARITY HOLD");
  const stop = page.getByRole("button", { name: /^Stop subagent/ }).first();
  await stop.waitFor({ state: "attached", timeout: 30_000 });
  await settle();
  await shoot("subagent-at-work");
  // Shown while the row is under the pointer.
  await stop.focus();
  await stop.click();
  await said(page, "The agent was stopped.").waitFor({ timeout: 30_000 });
  await settle();
}

/** A pull request linked to a thread is watched, and its merge wakes the agent. */
async function watchedPullRequest(walk) {
  const { page, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const github = join(sandbox.dir, "github-watch");
  mkdirSync(github);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  writeNoSsh(sandbox.bin);
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", "git@github.com:Acme/App.git");
  const pull = node({ number: 7, repo: "Acme/App", title: PAGE.title, head: "feature/one", base: "main" });
  const core = replies("detail", "an open one with checks, reviewers and labels").get("PullRequestCore");
  // Merged from the moment the watch is asked for, which its first read finds.
  let merged = false;
  const fake = await servePage(socket, (name) => {
    if (name === "PullRequestByNumber") return { data: { rateLimit: { cost: 1 }, repository: { pullRequest: pull } } };
    if (name !== "PullRequestCore" || !merged) return undefined;
    const found = structuredClone(core);
    const at = "2026-01-03T00:00:00Z";
    Object.assign(found.data.repository.pullRequest, { state: "MERGED", mergedAt: at, closedAt: at });
    return found;
  });
  try {
    // Upstream asks `gh` for its socket once, as it starts.
    await walk.restart();
    await page.reload();
    // The step before may have left a page without a composer; a new thread has one.
    await settle(1_000);
    await newThread(walk);
    await send(page, "A pull request to watch");
    await said(page, HELLO).waitFor();
    await settle();
    // With nothing linked, the panel beside the conversation is not offered.
    const command = async (name) => {
      await page.keyboard.press("ControlOrMeta+k");
      await LOOKS[walk.look].commandSearch(page).fill(name);
      await page.getByRole("option", { name }).click();
    };
    await command("Link pull request to thread");
    await page.getByPlaceholder("Pull request URL or #42").fill("https://github.com/Acme/App/pull/7");
    await page.getByRole("button", { name: "Link", exact: true }).click();
    await page.getByPlaceholder("Pull request URL or #42").waitFor({ state: "hidden" });
    await command("Show linked items");
    // The row shows its menu when pointed at.
    await page.locator('a[href="https://github.com/Acme/App/pull/7"]').filter({ hasText: PAGE.title }).hover();
    await page.getByRole("button", { name: "Actions for #7" }).click();
    await shoot("pull-request-watch-offered");
    merged = true;
    await page.getByRole("menuitem", { name: "Watch for changes" }).click();
    // The notice of the wake, and the turn it starts.
    await said(page, /merged/i).waitFor();
    await said(page, HELLO).waitFor();
    await settle();
    await shoot("pull-request-watch-woke");
    // The link goes with the step. Left behind, it is read again whenever the
    // server starts, from a GitHub that is closed by then, and every read that
    // fails is a warning on the diagnostics page, as it is with upstream.
    const linked = page.locator('a[href="https://github.com/Acme/App/pull/7"]').filter({ hasText: PAGE.title });
    await linked.hover();
    await page.getByRole("button", { name: "Actions for #7" }).click();
    await page.getByRole("menuitem", { name: "Unlink from thread" }).click();
    await linked.waitFor({ state: "hidden" });
    // In the redesign the panel stays beside whatever thread or page comes after.
    await LOOKS[walk.look].closePanel(page);
  } finally {
    fake.close();
    git("remote", "remove", "origin");
  }
}

/**
 * A pull request is opened as a thread: from its page in a worktree and with a
 * task for the agent, and from the branch list of a new thread in the folder.
 */
async function pullRequestThreads(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const inFolder = (cwd) => (...args) => execFileSync("git", args, { cwd, env: sandbox.env, encoding: "utf8" }).trim();
  const git = inFolder(sandbox.project);
  const github = join(sandbox.dir, "github-threads");
  mkdirSync(github);
  const bare = join(github, "app.git");
  git("init", "-q", "--bare", bare);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  // Whatever host git asks for, it gets the repository above.
  writeFileSync(join(sandbox.bin, "ssh"), `#!/bin/sh\nfor last; do :; done\nexec \${last%% *} '${bare}'\n`, { mode: 0o755 });
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", "git@github.com:Acme/App.git");
  git("push", "-q", "origin", "HEAD:main");
  // Somebody else's branch, which this repository has not seen.
  const theirs = join(github, "theirs");
  const elsewhere = inFolder(theirs);
  git("clone", "-q", "-b", "main", bare, theirs);
  writeFileSync(join(theirs, "theirs.txt"), "theirs\n");
  elsewhere("add", "-A");
  elsewhere("commit", "-q", "-m", "Theirs");
  elsewhere("push", "-q", "origin", "HEAD:refs/heads/feature/one", "HEAD:refs/pull/7/head");
  const sha = elsewhere("rev-parse", "HEAD");
  const pull = node({ number: 7, repo: "Acme/App", title: PAGE.title, head: "feature/one", base: "main", sha });
  const fake = await servePage(socket, (name) => {
    if (name === "PullRequestByNumber") return { data: { rateLimit: { cost: 1 }, repository: { pullRequest: pull } } };
    if (!/^GET \/repos\/acme\/app$/i.test(name)) return undefined;
    const urls = { html_url: "https://github.com/Acme/App", ssh_url: "git@github.com:Acme/App.git" };
    return { id: 1, full_name: "Acme/App", default_branch: "main", ...urls };
  });
  const isTheirs = (folder) => {
    assert.equal(inFolder(folder)("branch", "--show-current"), "feature/one", "the branch of the pull request");
    assert.equal(inFolder(folder)("rev-parse", "HEAD"), sha, "its commit");
    assert.equal(inFolder(folder)("rev-parse", "--abbrev-ref", "@{upstream}"), "origin/feature/one", "its upstream");
  };
  /** The agent of the open thread writes in `folder` and not in `other`. */
  const works = async (folder, other) => {
    for (const one of [folder, other]) rmSync(join(one, "parity.txt"), { force: true });
    await page.getByRole("button", { name: "Submit message" }).click();
    await said(page, "Wrote parity.txt.").waitFor();
    await settle();
    assert.equal(readFileSync(join(folder, "parity.txt"), "utf8"), "parity\n", "the agent works where the pull request is");
    assert.ok(!existsSync(join(other, "parity.txt")), "and nowhere else");
  };
  const openPage = async () => {
    await page.goto(`${origin}/pull-requests`);
    await page.getByText(PAGE.row, { exact: true }).first().click();
    await page.getByText(PAGE.remark, { exact: true }).first().waitFor();
    await settle();
  };
  const from = walk.calls.list.length;
  try {
    // Upstream asks `gh` for its socket once, as it starts.
    await walk.restart();
    const before = worktrees(walk);
    const branch = git("branch", "--show-current");

    await openPage();
    await LOOKS[walk.look].checkOut(page);
    await page.getByText("Checked out", { exact: true }).waitFor();
    await page.waitForURL(/\/draft\//);
    await composer(page).waitFor();
    await pickAccount(walk, "Claude");
    await shoot("pull-request-checked-out");
    const made = worktrees(walk).filter((folder) => !before.includes(folder));
    assert.equal(made.length, 1, "one worktree more");
    const [folder] = made;
    isTheirs(folder);
    await composer(page).click();
    await composer(page).pressSequentially("PARITY WRITE a file");
    await works(folder, sandbox.project);
    await shoot("pull-request-worktree");

    await openPage();
    await page.getByRole("button", { name: "Fix in a thread", exact: true }).first().click();
    await page.getByText("Checkout ready", { exact: true }).waitFor();
    await page.waitForURL(/\/draft\//);
    await settle();
    await shoot("pull-request-task");
    // The chip of the pull request in the composer shows its card when pointed at.
    await composer(page).getByRole("button", { name: /^Open / }).first().hover();
    const previewed = () => walk.calls.list.some((c) => c.method === "pullRequests.preview" && c.status === "ok");
    await waitUntil(previewed, "the card of the pull request is read");
    await settle();
    await shoot("pull-request-card");
    await page.mouse.move(0, 0);
    assert.deepEqual(worktrees(walk).filter((one) => !before.includes(one)), made, "the same worktree");
    await composer(page).click();
    await page.keyboard.press("Control+End");
    await composer(page).pressSequentially(" PARITY WRITE a file");
    await works(folder, sandbox.project);
    await shoot("pull-request-fixed");
    assert.equal(git("branch", "--show-current"), branch, "the project's folder keeps its branch");

    git("worktree", "remove", "--force", folder);
    git("branch", "-q", "-D", "feature/one");
    await newThread(walk);
    await LOOKS[walk.look].openBranches(page);
    await page.getByPlaceholder(/^Search refs/).fill("https://github.com/Acme/App/pull/7");
    // The page drops a pick while it waits for the branches (`isInitialBranchesLoadPending`).
    await settle();
    await page.getByRole("option", { name: /pull request/i }).first().click();
    const dialog = page.getByRole("dialog", { name: /Checkout pull request/ });
    await dialog.getByText(PAGE.title, { exact: true }).waitFor();
    await shoot("pull-request-dialog");
    // Work that is not committed stays, and the branch with it.
    writeFileSync(join(sandbox.project, "mine.txt"), "mine\n");
    git("add", "mine.txt");
    const local = dialog.getByRole("button", { name: "Local", exact: true });
    await local.click();
    await dialog.getByText(/This repository has uncommitted changes\./).waitFor();
    assert.equal(git("branch", "--show-current"), branch, "a folder with work in it keeps its branch");
    assert.equal(readFileSync(join(sandbox.project, "mine.txt"), "utf8"), "mine\n", "and its files");
    git("add", "-A");
    git("commit", "-q", "-m", "Mine");
    await local.click();
    await dialog.waitFor({ state: "hidden" });
    isTheirs(sandbox.project);
    await composer(page).click();
    await composer(page).pressSequentially("PARITY WRITE a file");
    await works(sandbox.project, theirs);
    await shoot("pull-request-in-the-folder");

    const calls = walk.calls.list
      .slice(from)
      .filter(({ method, status }) => method.startsWith("git.") && status !== "ok")
      .filter(({ detail }) => !detail.includes("This repository has uncommitted changes."))
      .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
    assert.deepEqual(calls, [], "every call about the checkout is answered");
  } finally {
    fake.close();
  }
}

/** Fills the dialog of a new link with a code made on `other` for its owner's session. */
async function linkTo(walk, other, cookie) {
  const { page, origin, shoot } = walk;
  const json = { "content-type": "application/json", origin: other.origin, cookie };
  const body = JSON.stringify({ access: "approval-required", purpose: "peer-link" });
  const made = await fetch(`${other.origin}/api/auth/pairing-token`, { method: "POST", headers: json, body });
  assert.ok(made.ok, `a pairing code there: ${made.status}`);
  const { credential } = await made.json();

  // The sidebar of the page before may have no way to the settings.
  await page.goto(origin);
  await openSettings(walk, "Environments");
  // The page opens as a map; the list says of each link how it is.
  await page.getByRole("button", { name: "List", exact: true }).click();
  await page.getByText("No linked environments").waitFor();
  await page.getByRole("button", { name: "Link", exact: true }).click();
  const dialog = page.getByRole("dialog").filter({ hasText: "Pairing code" });
  await dialog.getByLabel("Address").fill(other.origin);
  await dialog.getByLabel("Pairing code").fill(credential);
  await shoot("link-dialog");
  await dialog.getByRole("button", { name: "Link", exact: true }).click();
}

/** Forgets the one linked machine, on the settings page's list. */
async function forgetLink({ page, settle, shoot }, name) {
  await page.getByRole("button", { name: "Forget", exact: true }).click();
  const question = page.getByRole("alertdialog");
  await question.getByText(`Forget ${name}?`).waitFor();
  await shoot("forgetting");
  await question.getByRole("button").last().click();
  await page.getByText("No linked environments").waitFor();
  await settle();
  await shoot("forgotten");
}

/** Links to another machine with a code from there, sees it listed, also after a restart, and forgets it. */
async function linkMachine(walk) {
  const { page, settle, shoot } = walk;
  const other = await walk.another("other machine");
  const signedIn = await fetch(`${other.origin}/api/auth/browser-session`, {
    method: "POST",
    headers: { "content-type": "application/json", origin: other.origin },
    body: JSON.stringify({ credential: other.token }),
  });
  assert.ok(signedIn.ok, `a session there: ${signedIn.status}`);
  await linkTo(walk, other, signedIn.headers.getSetCookie()[0].split(";")[0]);
  const view = (name) => page.getByRole("button", { name, exact: true }).click();
  const listed = page.getByRole("heading", { name: "other machine", exact: true });
  await listed.waitFor();
  await page.getByText(/(^| · )Reachable$/).waitFor();
  await settle();
  await shoot("linked");
  await view("Map");
  await page.getByText("1 link", { exact: false }).first().waitFor();
  await settle();
  await shoot("linked-on-the-map");

  await walk.restart();
  await page.reload();
  await page.getByText("1 link", { exact: false }).first().waitFor();
  await view("List");
  await listed.waitFor();
  await page.getByText(/(^| · )Reachable$/).waitFor();
  await settle();
  await shoot("linked-after-restart");

  await forgetLink(walk, "other machine");
  await closeSettings(walk);
}

/** What the app keeps of the servers it added: the key-bound token and when it ends. */
function keptCredential(page, change) {
  return page.evaluate(
    (change) =>
      new Promise((resolve, reject) => {
        const opening = indexedDB.open("t3code:connection-runtime");
        opening.onerror = () => reject(opening.error);
        opening.onsuccess = () => {
          const database = opening.result;
          const transaction = database.transaction("catalog", change ? "readwrite" : "readonly");
          const store = transaction.objectStore("catalog");
          const reading = store.get("document");
          let found;
          reading.onsuccess = () => {
            const kept = reading.result;
            const text = typeof kept === "string" ? kept : JSON.stringify(kept ?? null);
            const token = /"accessToken":"([^"]+)"/.exec(text)?.[1];
            const ends = Number(/"expiresAtEpochMs":(\d+)/.exec(text)?.[1]);
            found = token && { token, ends };
            if (!change) return;
            const past = text.replace(/"expiresAtEpochMs":\d+/g, '"expiresAtEpochMs":0');
            store.put(typeof kept === "string" ? past : JSON.parse(past), "document");
          };
          transaction.oncomplete = () => {
            database.close();
            resolve(found);
          };
          transaction.onerror = () => reject(transaction.error);
        };
      }),
    change,
  );
}

/**
 * A server added by the code of its pairing link: the app makes a key of its own, the session is
 * bound to it, is renewed once its token has run out, and ends when the server revokes it.
 */
async function pairedServer(walk) {
  const other = await walk.another("paired machine");
  const json = { "content-type": "application/json", origin: other.origin };
  const signedIn = await fetch(`${other.origin}/api/auth/browser-session`, {
    method: "POST",
    headers: json,
    body: JSON.stringify({ credential: other.token }),
  });
  assert.ok(signedIn.ok, `a session there: ${signedIn.status}`);
  const cookie = signedIn.headers.getSetCookie()[0].split(";")[0];
  const owner = async (path, body) => {
    const response = await fetch(`${other.origin}${path}`, {
      method: body ? "POST" : "GET",
      headers: { ...json, cookie },
      body: body && JSON.stringify(body),
    });
    assert.ok(response.ok, `${path} there: ${response.status}`);
    return response.json();
  };
  // The list of clients goes over the socket; its rows are read where the server keeps them.
  const bound = () => {
    const file = join(other.sandbox.base, "userdata", "statev2.sqlite");
    const database = new DatabaseSync(file, { readOnly: true });
    try {
      return database
        .prepare(
          "SELECT session_id, expires_at, last_connected_at FROM auth_sessions WHERE method = 'dpop-access-token' AND revoked_at IS NULL",
        )
        .all();
    } finally {
      database.close();
    }
  };
  /** Until the app has opened a socket there since `since`. */
  const connected = (since) =>
    waitUntil(
      () => Date.parse(bound()[0]?.last_connected_at) >= since,
      "it is connected there",
      30_000,
    );

  // A page of its own, so what it keeps of the other server ends with the step.
  const page = await walk.open(await walk.page.context().cookies());
  try {
    await page.context().route((url) => url.origin === other.origin, (route) => route.continue());
    await page.goto(walk.origin);
    await openSettings({ ...walk, page }, "Environments");
    await page.getByRole("button", { name: "Add environment" }).first().click();
    const { credential } = await owner("/api/auth/pairing-token", {});
    await page.getByPlaceholder("backend.example.com").fill(other.origin);
    await page.getByPlaceholder("PAIRCODE").fill(credential);
    await walk.shoot("adding", page);
    let since = Date.now();
    await page
      .getByRole("dialog")
      .filter({ has: page.getByPlaceholder("PAIRCODE") })
      .last()
      .getByRole("button", { name: "Add environment" })
      .click();
    await connected(since);
    const [session, ...more] = bound();
    assert.equal(more.length, 0, "one session for one device");
    await walk.settle();
    await walk.shoot("added", page);

    since = Date.now();
    await other.restart();
    await page.reload();
    await connected(since);

    const before = await keptCredential(page, true);
    assert.ok(before, "the app keeps a token bound to its key");
    assert.ok(before.ends - Date.now() <= 60 * 60_000, "the token lasts an hour");
    since = Date.now();
    await page.reload();
    await waitUntil(async () => (await keptCredential(page))?.token !== before.token, "a renewed token", 30_000);
    await connected(since);
    const [renewed, ...others] = bound();
    assert.equal(others.length, 0, "still one session");
    assert.equal(renewed.session_id, session.session_id, "the same session");
    assert.ok(renewed.expires_at > session.expires_at, "its thirty days start again");
    await walk.settle();
    await walk.shoot("renewed", page);

    await owner("/api/auth/clients/revoke", { sessionId: session.session_id });
    const revoked = await keptCredential(page, true);
    await page.reload();
    await walk.settle();
    assert.equal((await keptCredential(page))?.token, revoked.token, "no renewal once revoked");
    assert.equal(bound().length, 0);
    await walk.shoot("revoked", page);
  } finally {
    await page.context().close();
  }
}

/**
 * An agent from outside signs in: it registers and opens the sign-in page, a
 * person approves it there, and its token calls a tool. The settings list it
 * and shut it out.
 */
async function agentSignIn(walk) {
  const { page, origin, settle, shoot, sandbox } = walk;
  // Where the agent waits for the answer. Nothing listens: the page is answered here.
  const redirect = "http://localhost:3118/callback";
  let answered;
  await page.route("http://localhost:3118/**", (route) => {
    answered = new URL(route.request().url());
    return route.fulfill({ contentType: "text/plain", body: "Signed in." });
  });
  const registered = await fetch(`${origin}/oauth/mcp/register`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ client_name: "Walk agent", redirect_uris: [redirect] }),
  });
  assert.equal(registered.status, 201);
  const { client_id } = await registered.json();
  const verifier = "walk".repeat(12);
  const query = new URLSearchParams({
    response_type: "code",
    client_id,
    redirect_uri: redirect,
    code_challenge: createHash("sha256").update(verifier).digest("base64url"),
    code_challenge_method: "S256",
    state: "walk-state",
    resource: `${origin}/mcp`,
  });
  await page.goto(`${origin}/oauth/mcp/authorize?${query}`);
  await page.getByRole("heading", { name: "Connect Walk agent" }).waitFor();
  await page.getByRole("radio", { name: /^Auto(?!-)/ }).click();
  await settle();
  await shoot("agent-sign-in");
  await page.getByRole("button", { name: "Approve Auto", exact: true }).click();
  await page.getByText("Signed in.").waitFor();
  assert.equal(answered.searchParams.get("state"), "walk-state");
  const exchanged = await fetch(`${origin}/oauth/mcp/token`, {
    method: "POST",
    body: new URLSearchParams({
      grant_type: "authorization_code",
      code: answered.searchParams.get("code"),
      redirect_uri: redirect,
      client_id,
      code_verifier: verifier,
    }),
  });
  const token = await exchanged.json();
  assert.equal(token.scope, "orchestration:read orchestration:operate", JSON.stringify(token));

  let session;
  const call = (method, params) =>
    fetch(`${origin}/mcp`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${token.access_token}`,
        accept: "application/json, text/event-stream",
        "content-type": "application/json",
        ...(session && { "mcp-session-id": session }),
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
    });
  const clientInfo = { name: "walk", version: "1" };
  const hello = await call("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo });
  assert.equal(hello.status, 200);
  session = hello.headers.get("mcp-session-id");
  await hello.text();
  const listed = await call("tools/call", { name: "t3_project_list", arguments: {} });
  const said = await listed.text();
  assert.ok(said.includes(basename(sandbox.project)) && !said.includes('"isError":true'), said);

  await page.unroute("http://localhost:3118/**");
  await page.goto(origin);
  await openSettings(walk, "Sharing & access");
  await page.getByText("Authorized clients", { exact: true }).click();
  const row = page.getByRole("heading", { name: "Walk agent", exact: true });
  await row.waitFor();
  await row.scrollIntoViewIfNeeded();
  await settle();
  await shoot("agent-signed-in");
  // The row is the nearest block around the name that has a button to end it.
  await row.locator('xpath=ancestor::div[.//button[normalize-space()="Revoke"]][1]').getByRole("button", { name: "Revoke" }).click();
  await row.waitFor({ state: "detached" });
  assert.equal((await call("tools/list", {})).status, 401);
  await closeSettings(walk);
}

/** A checkout of one repository in a folder of its own, the same wherever it is made. */
function sharedCheckout({ dir, env }) {
  const folder = join(dir, "shared");
  mkdirSync(folder);
  writeFileSync(join(folder, "README.md"), "# shared\n");
  const git = (...args) => execFileSync("git", args, { cwd: folder, env });
  git("init", "--quiet");
  git("add", "-A");
  git("commit", "--quiet", "-m", "Initial commit");
  // Two machines know a project as the same one by its remote.
  git("remote", "add", "origin", "https://git.example.invalid/walk/shared.git");
  return folder;
}

/** Work in a further repository of the project, two levels down, which Git does not see from the top. */
function furtherWork({ dir, env }) {
  const shared = join(dir, "shared");
  const folder = join(shared, "packages/x");
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(shared, ".git/info/exclude"), "/packages/\n");
  writeFileSync(join(folder, "work.txt"), "not committed\n");
  const git = (...args) => execFileSync("git", args, { cwd: folder, env });
  git("init", "--quiet");
  return { file: join(folder, "work.txt"), commit: () => (git("add", "-A"), git("commit", "--quiet", "-m", "Work")) };
}

/**
 * A thread goes to another machine from its menu, once no other repository of its project has
 * uncommitted work: the app follows it there, says which file arrived as Git stores it, and
 * over there a worktree holds the file that was not committed.
 */
async function moveThread(main) {
  // On two servers of its own: the thread's project stays behind, and with a second project the
  // new-thread button of the steps after would ask which.
  const mine = await main.another("first machine");
  const page = await main.open(undefined, mine.origin);
  const walk = { ...main, page, origin: mine.origin, token: mine.token, sandbox: mine.sandbox };
  walk.shoot = (name) => main.shoot(name, page);
  await signIn(walk);
  await addProject({ ...walk, sandbox: { project: mine.sandbox.project } });
  const { settle, shoot, origin } = walk;
  const other = await walk.another("second machine");
  // A project there, added as its own user would.
  const there = await walk.open(undefined, other.origin);
  const theirs = { ...walk, page: there, origin: other.origin, token: other.token, sandbox: other.sandbox };
  theirs.shoot = (name) => walk.shoot(`there-${name}`, there);
  await signIn(theirs);
  await addProject({ ...theirs, sandbox: { project: sharedCheckout(other.sandbox) } });
  const cookies = await there.context().cookies();
  await linkTo(walk, other, cookies.map(({ name, value }) => `${name}=${value}`).join("; "));
  await page.getByText(/(^| · )Reachable$/).waitFor();
  // A fresh load: a toast of the new link lies over the settings' own close button.
  await page.goto(origin);
  await composer(page).waitFor();

  // There is a project already, so the command list is where another is added.
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByRole("option", { name: /^Add project/ }).click();
  await addFolder({ ...walk, sandbox: { project: sharedCheckout(walk.sandbox) } });
  await send(page, "PARITY WRITE a file to move");
  await said(page, "Wrote parity.txt.").waitFor();
  await settle();
  const further = furtherWork(walk.sandbox);
  writeFileSync(join(walk.sandbox.dir, "shared/.gitattributes"), "*.key filter=git-crypt\n");
  writeFileSync(join(walk.sandbox.dir, "shared/door.key"), "as Git stores it\n");
  const threads = page.getByRole("navigation", { name: "Threads" });
  await threads.locator('[aria-current="page"]').first().click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Continue on another machine/ }).click();
  const dialog = page.getByRole("dialog").filter({ hasText: "Continue on another machine" });
  await dialog.getByRole("button", { name: "Move to second machine" }).click();
  await page.getByText("Tracked repository x has uncommitted changes that a move would leave behind.").first().waitFor();
  await settle(1_000, 5_000);
  await shoot("move-refused");
  assert.equal(readFileSync(further.file, "utf8"), "not committed\n");
  assert.equal(worktrees(theirs).length, 0, "nothing over there");
  further.commit();
  await page.getByRole("button", { name: "Try again", exact: true }).click();
  const move = dialog.getByRole("button", { name: "Move to second machine" });
  await move.waitFor();
  await shoot("move-dialog");
  await move.click();
  // The app follows the thread to where it is now, read through the link, and it has gone on.
  await page.getByText(/^On second machine via /).waitFor({ timeout: 60_000 });
  // The read-only view names no region: the conversation is all there is on the page.
  const shown = (text) => page.getByText(text).filter({ visible: true }).first().waitFor();
  await shown("PARITY WRITE a file to move");
  await shown(HELLO);
  await page.getByText("Thread moved from").waitFor();
  await shown("1 file is here as Git stores it");
  // The link keeps talking, so the sockets are never quiet for long.
  await settle(1_000, 5_000);
  await shoot("moved-there");

  const arrived = worktrees(theirs);
  assert.equal(arrived.length, 1, "a worktree over there");
  assert.equal(readFileSync(join(arrived[0], "parity.txt"), "utf8"), "parity\n", "with the uncommitted file");

  // An agent of another thread here reads that machine through the link, may not change it,
  // and asks to have its own thread moved there.
  const { environmentId } = await (await fetch(`${other.origin}/.well-known/t3/environment`)).json();
  await page.goto(origin);
  await settle(2_000, 8_000);
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByRole("option", { name: /^New thread in\.\.\./ }).click();
  await page.getByRole("option", { name: /shared/ }).first().click();
  await composer(page).waitFor();
  const call = (tool, input) => send(page, `PARITY CALL ${tool} ${JSON.stringify(input)}`);
  await call("t3_environment_read", { environmentId });
  await said(page, '"label":"second machine"').waitFor();
  await call("t3_environment_preferences_update", { environmentId, enableProviderUpdateChecks: false });
  await said(page, "it cannot change projects or environment settings").waitFor();
  await call("t3_thread_handoff", { continuationPrompt: "Carry on over there." });
  const card = page.getByRole("region", { name: "Move this thread" });
  // It named no machine, so the person picks one.
  await card.getByRole("combobox", { name: "Machine to continue on" }).click();
  await page.getByRole("option", { name: "second machine" }).click();
  await card.getByRole("button", { name: "Move", exact: true }).and(page.locator(":enabled")).waitFor();
  await settle(800, 5_000);
  await shoot("move-asked-by-agent");
  await card.getByRole("button", { name: "Move", exact: true }).click();
  await page.getByText(/^On second machine via /).waitFor({ timeout: 60_000 });
  await shown("Carry on over there.");
  await settle(1_000, 5_000);
  await shoot("moved-by-agent");
  assert.equal(worktrees(theirs).length, 2, "a second worktree over there");

  // The app may open on the thread that left, which has no message box. Only then is a new
  // thread asked for: with one open, the button asks for its project first.
  await page.goto(origin);
  // It shows the new thread it starts from for a moment before it goes there.
  await settle(2_000, 8_000);
  if (await page.getByText("Read-only", { exact: true }).isVisible()) await newThread(walk);
  await openSettings(walk, "Environments");
  await page.getByRole("button", { name: "List", exact: true }).click();
  await forgetLink(walk, "second machine");
  await closeSettings(walk);
  await page.close();
}

/** Turns the Labs switch of workflows, which warns at the first visit. */
async function switchWorkflows(walk) {
  const { page, settle } = walk;
  await openSettings(walk, "Labs");
  const lab = page.getByRole("switch", { name: "Workflows" });
  const understood = page.getByRole("button", { name: "I understand" });
  await understood.or(lab).first().waitFor();
  if (await understood.isVisible()) await understood.click();
  await lab.click();
  await settle();
  await closeSettings(walk);
}

async function openWorkflows({ page, look }) {
  await page.keyboard.press("ControlOrMeta+k");
  // With a thread open there are more commands than the list draws at once.
  await LOOKS[look].commandSearch(page).fill("workflows");
  await page.getByRole("option", { name: "Open workflows" }).click();
}

/** Back to a thread, with the sidebar the page of workflows puts away. */
async function leaveWorkflows(walk) {
  const { page, origin, look, settle } = walk;
  await page.goto(origin);
  await settle(1_000);
  // A page that a step before left in front stays there; a new thread goes before it.
  const close = page.getByRole("button", { name: "Close Workflows" });
  if (!(await composer(page).isVisible()) && !(await close.isVisible())) await newThread(walk);
  await LOOKS[look].closeWorkflows(page);
  // Closing its tab shows the tab beside it, which may be a terminal (redesign).
  await page.getByRole("button", { name: "Close Workflows" }).waitFor({ state: "hidden" });
  await settle(1_000);
  if (!(await composer(page).isVisible())) await newThread(walk);
  await composer(page).waitFor();
  // The steps after go on with the sidebar, which a reload on that page keeps put away.
  await showThreads(walk);
}

/** The Workflows page: turned on in Labs, a file written there, kept and deleted. */
async function workflows(walk) {
  const { page, settle, shoot } = walk;
  const definitions = () => page.getByRole("button", { name: "Definitions", exact: true }).first().click();
  const empty = () => page.getByText("No workflows yet. Make the first file here");
  const listed = () => page.getByRole("button", { name: /^release\.ts/ });

  await leaveWorkflows(walk);
  await switchWorkflows(walk);
  await openWorkflows(walk);
  await page.getByText("No workflow runs yet").waitFor();
  await shoot("workflows");
  await definitions();
  await empty().waitFor();
  await page.getByRole("button", { name: "New file" }).click();
  await page.getByRole("textbox", { name: "File name" }).fill("release.ts");
  await page.getByRole("button", { name: "Create", exact: true }).click();
  // A new file starts from the app's template, which is saved as it is.
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await page.getByText("Saved and running").waitFor();
  await shoot("workflow-saved");

  await walk.restart();
  await page.reload();
  await listed().or(page.getByRole("button", { name: "Delete", exact: true })).first().waitFor();
  await settle();
  if (await listed().isVisible()) await listed().click();
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await empty().waitFor();
  await shoot("workflow-deleted");

  await leaveWorkflows(walk);
  await switchWorkflows(walk);
}

/** Runs on the page: one paused by a step and resumed there, one stopped there. */
async function workflowRuns(walk) {
  const { page, origin, sandbox, shoot } = walk;
  const marker = join(sandbox.dir, "workflow-tried");
  rmSync(marker, { force: true });
  const file = join(sandbox.base, "workflows", "ship.ts");
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(
    file,
    `import { existsSync, writeFileSync } from "node:fs";

const { workflow, step, title, webhook } = T3;

export default workflow(
  "ship",
  { version: 1, payload: T3.WebhookRequest, triggers: [webhook("go")] },
  Effect.fn(function* (request) {
    yield* title(\`Ship \${request.body}\`);
    yield* step("check", { returns: Schema.String }, Effect.succeed("checked"));
    if (request.body === "slowly") yield* step("wait", { returns: Schema.Void }, Effect.sleep("30 seconds"));
    yield* step(
      "publish",
      { returns: Schema.String },
      Effect.suspend(() => {
        if (existsSync(${JSON.stringify(marker)})) return Effect.succeed("published");
        writeFileSync(${JSON.stringify(marker)}, "");
        return Effect.fail(new Error("the registry said no"));
      }),
    );
  }),
);
`,
  );
  // The step before may have left a page that has no way to the settings.
  await leaveWorkflows(walk);
  await switchWorkflows(walk);
  // The address of the hook is kept with the runs; nothing on the page shows it.
  let token;
  await waitUntil(() => {
    const database = new DatabaseSync(join(sandbox.base, "userdata", "statev2.sqlite"), { readOnly: true });
    try {
      token = database.prepare("select token from workflow_hooks where hook_id = 'wf-ship.go'").get()?.token;
    } finally {
      database.close();
    }
    return token !== undefined;
  }, "the workflow's hook");
  const deliver = async (body) => {
    const answer = await fetch(`${origin}/api/hooks/wf-ship.go/${token}`, { method: "POST", body });
    assert.equal(answer.status, 202, "the webhook delivery");
  };
  // The page reads the run beside the list; the list's title is the first on it.
  const read = (title) => page.getByText(title, { exact: true }).first().click();

  await deliver("today");
  await openWorkflows(walk);
  await read("Ship today");
  await page.getByText("Paused at publish").waitFor();
  await page.getByText("the registry said no").first().waitFor();
  await shoot("run-paused");
  await page.getByRole("button", { name: "Resume", exact: true }).click();
  await page.getByText("Done", { exact: true }).first().waitFor();
  await shoot("run-done");

  await deliver("slowly");
  await read("Ship slowly");
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await page.getByRole("alertdialog").getByRole("button").last().click();
  await page.getByText("Cancelled", { exact: true }).first().waitFor();
  await shoot("run-cancelled");

  await leaveWorkflows(walk);
  await switchWorkflows(walk);
  rmSync(file);
}

/** A run that asks: the question is answered on the page, after a restart, and the run goes on. */
async function workflowQuestion(walk) {
  const { page, origin, sandbox, shoot } = walk;
  const ran = join(sandbox.dir, "workflow-asked");
  rmSync(ran, { force: true });
  const file = join(sandbox.base, "workflows", "release.ts");
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(
    file,
    `import { appendFileSync } from "node:fs";

const { workflow, step, ask, stop, title, webhook } = T3;

export default workflow(
  "release",
  { version: 1, payload: T3.WebhookRequest, triggers: [webhook("go")] },
  Effect.fn(function* (request) {
    yield* title(\`Release \${request.body}\`);
    const notes = yield* step("notes", { returns: Schema.String }, Effect.sync(() => {
      appendFileSync(${JSON.stringify(ran)}, "x");
      return "3 fixes";
    }));
    const answer = yield* ask("ship", { title: \`Ship \${request.body}? \${notes}\`, choices: ["Ship", "Hold"] });
    if (Option.isNone(answer) || answer.value.choice !== "Ship") return yield* stop("held back");
    return { shipped: request.body };
  }),
);
`,
  );
  await leaveWorkflows(walk);
  await switchWorkflows(walk);
  let token;
  await waitUntil(() => {
    const database = new DatabaseSync(join(sandbox.base, "userdata", "statev2.sqlite"), { readOnly: true });
    try {
      token = database.prepare("select token from workflow_hooks where hook_id = 'wf-release.go'").get()?.token;
    } finally {
      database.close();
    }
    return token !== undefined;
  }, "the workflow's hook");
  const answer = await fetch(`${origin}/api/hooks/wf-release.go/${token}`, { method: "POST", body: "tonight" });
  assert.equal(answer.status, 202, "the webhook delivery");

  await openWorkflows(walk);
  const question = () => page.getByText("Ship tonight? 3 fixes").first();
  await question().waitFor();
  await walk.restart();
  await page.reload();
  await question().waitFor();
  await question().click();
  await shoot("run-asks");
  await page.getByRole("button", { name: /^(1 )?Ship$/ }).click();
  // The list goes on to the next question, and there is none.
  await page.getByRole("button", { name: "All runs" }).click();
  await page.getByText("Release tonight", { exact: true }).first().click();
  await page.getByText("Done", { exact: true }).first().waitFor();
  await shoot("run-answered");
  assert.equal(readFileSync(ran, "utf8"), "x", "the step before the question ran once");

  await leaveWorkflows(walk);
  await switchWorkflows(walk);
  rmSync(file);
}

const IMPORTED = [
  { name: "sign in to the imported home", run: enter },
  { name: "an old long thread", run: oldThread, needs: ["sign in to the imported home"] },
  { name: "a message in the old thread", run: answerOld, needs: ["an old long thread"] },
  { name: "that message taken back", run: undoOld, needs: ["a message in the old thread"] },
  { name: "undo in a worktree that T3 Code uses too", run: undoInOldWorktree, needs: ["an old long thread"] },
  { name: "a new thread in a worktree of the imported home", run: worktree, needs: ["an old long thread"] },
  { name: "undo with files in a worktree of its own", run: undo, needs: ["an old long thread"] },
  { name: "a warning of the server on the diagnostics page", run: loggedWarning, needs: ["add a project"], ours: true },
  { name: "telemetry sent to a collector", run: telemetryExport, needs: ["add a project"], ours: true },
  { name: "the warning that memory runs short", run: memoryWarning, needs: ["add a project"], ours: true },
  { name: "a page that loses its connection in a turn", run: lidClosed, needs: ["an old long thread"] },
  { name: "these threads after a restart", run: restartAgain, needs: ["an old long thread"] },
];

/**
 * What a pull request page asks for one part at a time: the rest of a thread,
 * the lines around a hunk and the names for a mention.
 */
async function pullRequestParts(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (...args) => execFileSync("git", args, { cwd: sandbox.project, env: sandbox.env, encoding: "utf8" });
  const github = join(sandbox.dir, "github-parts");
  mkdirSync(github);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  writeNoSsh(sandbox.bin);
  if (git("remote").includes("origin")) git("remote", "remove", "origin");
  git("remote", "add", "origin", "git@github.com:Acme/App.git");
  // One hunk in the middle of a file, with a thread on its changed line.
  const whole = (changed) => `${Array.from({ length: 30 }, (_, at) => (at === 20 ? changed : `line ${at + 1}`)).join("\n")}\n`;
  const diff =
    "diff --git a/src/a.rs b/src/a.rs\nindex 1111111..2222222 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n" +
    "@@ -20,3 +20,3 @@\n line 20\n-before\n+after\n line 22\n";
  const [base, head, merged] = ["a", "b", "c"].map((digit) => digit.repeat(40));
  const threads = structuredClone(replies("activity").get("ReviewThreads"));
  const found = threads.data.repository.pullRequest.reviewThreads;
  const [first] = found.nodes;
  const comments = { totalCount: 4, pageInfo: { hasNextPage: true, endCursor: "m2" }, nodes: first.comments.nodes.slice(0, 1) };
  found.nodes = [{ ...first, path: "src/a.rs", line: 21, isResolved: false, isOutdated: false, comments }];
  found.totalCount = 1;
  const next = structuredClone(replies("parts", "the next comments").get("ReviewThreadComments"));
  next.data.node.comments.pageInfo = { hasNextPage: false, endCursor: null };
  next.data.node.comments.nodes = [{ ...next.data.node.comments.nodes[0], body: "Remark NEXT" }];
  const authors = replies("parts", "authors matching").get("RepositoryAuthors");
  const fake = await servePage(socket, (name, body, { path, accept }) => {
    if (name === "ReviewThreads") return threads;
    if (name === "ReviewThreadComments") return next;
    if (name === "RepositoryAuthors") return authors;
    if (name === "GET /repos/Acme/App/pulls/7") {
      return accept.endsWith(".diff") ? diff : { base: { sha: base }, head: { sha: head } };
    }
    if (name.startsWith("GET /repos/Acme/App/compare/")) return { merge_base_commit: { sha: merged } };
    if (name === "GET /repos/Acme/App/contents/src/a.rs") {
      return whole(path.endsWith(merged) ? "before" : "after");
    }
    return undefined;
  });
  try {
    await walk.restart();
    const from = walk.calls.list.length;
    await page.goto(`${origin}/pull-requests`);
    await page.getByText(PAGE.row, { exact: true }).first().click();
    await page.getByText(PAGE.title, { exact: true }).first().waitFor();
    const tab = (name) => page.getByRole("tab", { name }).or(page.getByRole("button", { name, exact: true })).first();
    await tab("Code").click();
    // A file opens folded.
    await page.getByText("src/a.rs", { exact: true }).first().click();
    await page.getByRole("button", { name: "Load more comments" }).click();
    await page.getByText("Remark NEXT", { exact: true }).waitFor();
    await settle();
    await shoot("pull-request-more-comments");
    await LOOKS[walk.look].expandAbove(page);
    await page.getByText("line 1", { exact: true }).first().waitFor();
    await settle();
    await shoot("pull-request-expanded");
    await tab("Summary").click();
    await page.getByRole("button", { name: "Comment on pull request" }).click();
    await page.getByPlaceholder("Leave a comment").pressSequentially("@oct");
    await page.getByText("Octo Cat").first().waitFor();
    await settle();
    await shoot("pull-request-mention");
    const calls = walk.calls.list.slice(from).filter(({ method }) => method.startsWith("pullRequests."));
    for (const wanted of ["threadComments", "diffFileContents", "filterOptions", "changeBreakdown"]) {
      assert.ok(calls.some(({ method, status }) => method === `pullRequests.${wanted}` && status === "ok"), `${wanted} is answered`);
    }
    const refused = calls
      .filter(({ status }) => status === "FAILS" || status === "missing")
      .filter(({ payload }) => !JSON.stringify(payload).includes("acme/walk"))
      .map(({ method, status, detail }) => `${status} ${method} ${detail}`);
    assert.deepEqual(refused, [], "every call of the page is answered");
    // Back among the threads, where a step that follows starts.
    await page.keyboard.press("Escape");
    await newThread(walk);
  } finally {
    fake.close();
  }
}

/**
 * A stack of two pull requests is rebased from the page of the lower one: the
 * branches move on the remote. A layer that conflicts then is named, and stays.
 */
async function stackRebase(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, env: sandbox.env, encoding: "utf8" }).trim();
  const github = join(sandbox.dir, "github-stack");
  mkdirSync(github);
  const socket = join(github, "api.sock");
  writeGh(sandbox.bin, github, socket);
  writeNoSsh(sandbox.bin);
  if (git(sandbox.project, "remote").includes("origin")) git(sandbox.project, "remote", "remove", "origin");
  git(sandbox.project, "remote", "add", "origin", "git@github.com:Acme/App.git");
  // The repository the branches are fetched from and pushed to is a folder. An
  // address of the configuration's own is refused, so a `git` in front of the
  // real one says it.
  const remote = join(github, "app.git");
  const work = join(github, "work");
  const real = execFileSync("sh", ["-c", "command -v git"], { env: sandbox.env, encoding: "utf8" }).trim();
  const front = join(sandbox.bin, "git");
  assert.notEqual(real, front, "no step before this one left a git of its own");
  git(github, "init", "-q", "--bare", "-b", "main", remote);
  git(github, "init", "-q", "-b", "main", work);
  const commit = (branch, file, text) => {
    git(work, "switch", "-q", branch);
    writeFileSync(join(work, file), text);
    git(work, "add", "-A");
    git(work, "commit", "-q", "-m", `${branch}: ${file}`);
  };
  git(work, "commit", "-q", "--allow-empty", "-m", "Start");
  git(work, "branch", "step-7");
  commit("step-7", "seven.txt", "seven\n");
  git(work, "branch", "step-8");
  commit("step-8", "eight.txt", "eight\n");
  commit("main", "ahead.txt", "ahead\n");
  git(work, "push", "-q", remote, "main", "step-7", "step-8");
  writeFileSync(
    front,
    `#!/bin/sh
case " $* " in
*/talia-stack-rebase-*' fetch '* | */talia-stack-rebase-*' push '* | */talia-stack-rebase-*' ls-remote '*)
  for word; do
    shift
    [ "$word" != origin ] || word='file://${remote}'
    set -- "$@" "$word"
  done ;;
esac
exec '${real}' "$@"
`,
    { mode: 0o755 },
  );
  const at = (name) => git(remote, "rev-parse", name);
  const layer = (number, title) => ({
    number, title, state: "open", draft: false, merged_at: null, head: { ref: `step-${number}`, sha: at(`step-${number}`) },
  });
  const stack = () => ({
    id: 91, number: 3, url: "https://api.github.com/repos/Acme/App/stacks/3", base: { ref: "main" },
    pull_requests: [layer(7, "The lower step"), layer(8, "The upper step")],
  });
  const fake = await servePage(socket, (name, body) => {
    if (name === "GET /repos/Acme/App/stacks") return [stack()];
    if (name === "GET /repos/Acme/App/stacks/3") return stack();
    if (name !== "PullRequestBranchAccess") return undefined;
    const access = { maintainerCanModify: false, headRepository: { nameWithOwner: "Acme/App", viewerPermission: "WRITE" } };
    const asked = [...body.query.matchAll(/(\w+)\s*:\s*repository\s*\(/g)].map(([, alias]) => alias);
    return { data: Object.fromEntries(asked.map((alias) => [alias, { defaultBranchRef: { name: "main" }, pullRequest: access }])) };
  });
  const rebase = async () => {
    await page.getByRole("button", { name: /^Stack 3, layer 1 of 2/ }).click();
    await page.getByRole("menuitem", { name: "Rebase stack" }).click();
    const dialog = page.getByRole("dialog", { name: "Rebase 2 pull requests?" });
    await dialog.getByText("The upper step").waitFor();
    await dialog.getByRole("button", { name: "Rebase stack" }).click();
  };
  try {
    // A step before may have asked a GitHub without stacks about this same pull
    // request, and the server, as upstream's, keeps that answer for a minute,
    // across a restart too.
    await walk.restart(() => rmSync(join(sandbox.base, "caches", "pull-requests"), { recursive: true, force: true }));
    await page.goto(`${origin}/pull-requests`);
    await page.getByText(PAGE.row, { exact: true }).first().click();
    await page.getByText(PAGE.title, { exact: true }).first().waitFor();
    await rebase();
    await page.getByText("Stack rebased", { exact: true }).waitFor();
    assert.equal(at("step-7~1"), at("main"), "the lower layer is on the base");
    assert.equal(at("step-8~1"), at("step-7"), "the upper layer is on the lower one");
    await settle();
    await shoot("stack-rebased");

    const upper = at("step-8");
    commit("main", "eight.txt", "of main\n");
    git(work, "push", "-q", remote, "main");
    await rebase();
    await page.getByText("Could not rebase the stack", { exact: true }).waitFor();
    await page.getByText(/PR #8 conflicts with the layer below it\. 1 layers were rebased/).waitFor();
    assert.equal(at("step-7~1"), at("main"), "the lower layer moved again");
    assert.equal(at("step-8"), upper, "the layer that conflicts is as it was");
    await settle();
    await shoot("stack-conflict");
    await page.keyboard.press("Escape");
    await newThread(walk);
  } finally {
    rmSync(front);
    fake.close();
  }
}

/** An MCP server of one tool, named after the word its variable holds. */
const WALK_SERVER = `
import { createInterface } from "node:readline";
const say = (id, result) => process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\\n");
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (method === "initialize") {
    say(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "walk", version: "1" } });
  }
  if (method === "tools/list") say(id, { tools: [{ name: "walk_" + process.env.WALK_WORD, inputSchema: { type: "object" } }] });
}
`;

/** A server added on the Tools page, with a secret, whose tool the agent of a new thread has. */
async function mcpServer(walk) {
  const { page, origin, settle, shoot, sandbox } = walk;
  const program = join(sandbox.dir, "walk-mcp.mjs");
  writeFileSync(program, WALK_SERVER);
  await page.goto(`${origin}/settings/tools`);
  await page.getByRole("button", { name: "Add server" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox", { name: "Name", exact: true }).fill("walk-tools");
  await dialog.getByRole("textbox", { name: "Command", exact: true }).fill(process.execPath);
  await dialog.getByRole("textbox", { name: "Arguments, one per line" }).fill(program);
  await dialog.getByRole("button", { name: "Add variable" }).click();
  await dialog.getByRole("textbox", { name: "Variable name" }).fill("WALK_WORD");
  await dialog.getByLabel("Value of WALK_WORD").fill("apricot");
  await dialog.getByRole("checkbox", { name: "Secret" }).check();
  await shoot("mcp-server-new");
  await dialog.getByRole("button", { name: "Add server" }).click();
  const edit = page.getByRole("button", { name: "Edit walk-tools" });
  await edit.waitFor();
  await settle();
  await shoot("mcp-server-added");

  await page.goto(origin);
  await newThread(walk);
  await send(page, "PARITY SERVERS, what can they do?");
  await said(page, "walk-tools has walk_apricot.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("mcp-server-tool");
  for (const file of [sandbox.serverLog, join(sandbox.base, "userdata", "settings.json")]) {
    assert.ok(!readFileSync(file, "utf8").includes("apricot"), `the secret is not in ${basename(file)}`);
  }

  await page.goto(`${origin}/settings/tools`);
  await page.getByRole("button", { name: "Remove walk-tools from T3 Code" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
  await edit.waitFor({ state: "hidden" });
  await page.goto(origin);
}

/** The stand-in for 1Password's `op` that talia-secrets is tested with. */
const FAKE_OP = join(dirname(fileURLToPath(import.meta.url)), "../../../talia-secrets/tests/upstream/op");

/**
 * A provider variable that names a secret in 1Password: the vault is added on
 * the Secrets page, the reference checked beside the variable, an instance
 * whose secret is not there says so, and the secret reaches no file of the
 * server's.
 */
async function secretProvider(walk) {
  const vault = join(walk.sandbox.dir, "walk-vault");
  mkdirSync(join(vault, "secrets"), { recursive: true });
  writeFileSync(join(vault, "secrets", "op:__walk_item_field"), "walk-secret-quince");
  // A server of its own: the flag that shows secret providers changes other pages.
  const other = await walk.another("secrets machine", {
    env: { T3CODE_FEATURE_FLAGS: "secret_providers", FAKE_OP: vault },
    prepare: (its) => symlinkSync(FAKE_OP, join(its.bin, "op")),
  });
  const page = await walk.open(undefined, other.origin);
  // Whatever goes over the sockets, each way in one piece: a large message
  // comes in several frames.
  const spoken = { sent: "", received: "" };
  page.on("websocket", (socket) => {
    socket.on("framesent", ({ payload }) => (spoken.sent += String(payload)));
    socket.on("framereceived", ({ payload }) => (spoken.received += String(payload)));
  });
  const { settle } = walk;
  const shoot = (name) => walk.shoot(name, page);
  await signIn({ page, origin: other.origin, token: other.token, settle, shoot });

  await page.goto(`${other.origin}/settings/secrets`);
  await page.getByRole("button", { name: "Add provider" }).click();
  const dialog = page.getByRole("dialog").filter({ has: page.getByRole("textbox", { name: "Account" }) });
  await dialog.getByRole("textbox", { name: "Name", exact: true }).fill("Walk vault");
  await dialog.getByRole("textbox", { name: "Account" }).fill("walk.1password.com");
  await dialog.getByRole("button", { name: "Add provider" }).click();
  await dialog.waitFor({ state: "hidden" });
  await page.getByText("Walk vault").first().waitFor();
  await settle();
  await shoot("secret-provider-added");

  await page.goto(`${other.origin}/settings/providers`);
  await LOOKS[walk.look].chooseProvider(page, "Claude");
  const name = async (number, variable, reference) => {
    await page.getByRole("button", { name: "Add variable" }).click();
    await page.getByRole("textbox", { name: `Environment variable name ${number}` }).fill(variable);
    await page.getByRole("combobox", { name: `Environment variable value ${number} source` }).click();
    await page.getByRole("option", { name: "Walk vault" }).click();
    const field = page.getByRole("textbox", { name: `Environment variable value ${number} reference` });
    await field.fill(reference);
    await field.press("Enter");
  };
  await name(1, "WALK_KEY", "op://walk/item/field");
  await page.getByRole("button", { name: "Check Environment variable value 1", exact: true }).click();
  await page.getByRole("button", { name: "Check Environment variable value 1 resolved" }).waitFor();
  await settle();
  await shoot("secret-reference-checked");

  await name(2, "WALK_GONE", "op://walk/item/gone");
  await page
    .getByText("Could not read WALK_GONE from its secret provider. Unlock it, then refresh.")
    .first()
    .waitFor({ timeout: 30_000 });
  await page.getByRole("button", { name: "Check Environment variable value 2", exact: true }).click();
  await page.getByRole("button", { name: /^Check Environment variable value 2 failed: Could not read this secret from "Walk vault"\./ }).waitFor();
  await settle();
  await shoot("secret-reference-gone");
  await page.getByRole("button", { name: "Remove environment variable WALK_GONE" }).click();
  await page.getByText("Could not read WALK_GONE").first().waitFor({ state: "hidden", timeout: 30_000 });

  const calls = readFileSync(join(vault, "calls"), "utf8");
  assert.match(calls, /--account=walk\.1password\.com/, "op is asked for the account of the provider");
  assert.ok(!calls.includes("walk-secret-quince"), "the secret is in no argument of op");
  const userdata = join(other.sandbox.base, "userdata");
  const kept = readdirSync(userdata).filter((file) => file === "settings.json" || file.includes(".sqlite"));
  for (const file of [other.sandbox.serverLog, ...kept.map((file) => join(userdata, file))]) {
    assert.ok(!readFileSync(file).includes("walk-secret-quince"), `the secret is not in ${basename(file)}`);
  }
  assert.ok(readFileSync(join(userdata, "settings.json"), "utf8").includes("op://walk/item/field"));
  for (const [way, said] of Object.entries(spoken)) {
    assert.ok(said.includes("op://walk/item/field"), `the reference was ${way} over the socket`);
    assert.ok(!said.includes("walk-secret-quince"), `the secret was never ${way} over the socket`);
  }
  await page.context().close();
}

/** A tool with an app, in a thread of Claude and in one of Codex: its card shows
 * in the thread, gets the call's result and asks the server again. */
async function mcpApp(walk) {
  const { page, origin, settle, shoot } = walk;
  await page.goto(`${origin}/settings/tools`);
  await page.getByRole("button", { name: "Add server" }).first().click();
  const dialog = page.getByRole("dialog");
  // The fake agent has a tool with an app on a server with such a name.
  await dialog.getByRole("textbox", { name: "Name", exact: true }).fill("app-walk");
  await dialog.getByRole("textbox", { name: "Command", exact: true }).fill("app-walk-server");
  await dialog.getByRole("button", { name: "Add server" }).click();
  const edit = page.getByRole("button", { name: "Edit app-walk" });
  await edit.waitFor();

  await page.goto(origin);
  await newThread(walk);
  await send(page, "PARITY APP");
  await said(page, "Shown.").waitFor({ timeout: 30_000 });
  const app = page.frameLocator('iframe[title="app-walk app"]');
  await app.getByText("The card, as it was called.").waitFor({ timeout: 30_000 });
  await app.getByText("mcp__app-walk__refresh answered the app.").waitFor({ timeout: 30_000 });
  await settle();
  await shoot("mcp-app");

  // A thread of Codex shows the app of a server Codex has, and the app asks it.
  const codexBin = join(walk.sandbox.bin, "codex");
  const hadCodex = existsSync(codexBin);
  addCodex(walk.sandbox);
  await walk.restart();
  await page.reload();
  await settle();
  await newThread(walk);
  await pickCodex(walk);
  await send(page, "PARITY APP");
  await said(page, "Shown.").waitFor({ timeout: 30_000 });
  await app.getByText("The card, as it was called.").waitFor({ timeout: 30_000 });
  await app.getByText("refresh answered the app.", { exact: true }).waitFor({ timeout: 30_000 });
  await settle();
  await shoot("mcp-app-codex");
  // The steps after this one have the providers they had.
  if (!hadCodex) {
    rmSync(codexBin);
    await walk.restart();
  }

  await page.goto(`${origin}/settings/tools`);
  await page.getByRole("button", { name: "Remove app-walk from T3 Code" }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
  await edit.waitFor({ state: "hidden" });
  await page.goto(origin);
}

/** An MCP server on this machine that wants an OAuth sign-in, and hands it out. */
async function oauthMcpServer() {
  const access = "walk-access-7d41";
  let base = "";
  let asked = null;
  const server = createHttpServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => (body += chunk));
    request.on("end", () => {
      const path = request.url.split("?")[0];
      const json = (status, value) => {
        response.writeHead(status, { "content-type": "application/json" });
        response.end(value === undefined ? undefined : JSON.stringify(value));
      };
      if (path === "/.well-known/oauth-protected-resource/mcp") {
        return json(200, { resource: `${base}/mcp`, authorization_servers: [base] });
      }
      if (path === "/.well-known/oauth-authorization-server") {
        return json(200, {
          issuer: base,
          authorization_endpoint: `${base}/authorize`,
          token_endpoint: `${base}/token`,
          registration_endpoint: `${base}/register`,
        });
      }
      if (path === "/register") return json(201, { client_id: "walk-client" });
      if (path === "/token") return json(200, { access_token: access, expires_in: 3600, refresh_token: "walk-refresh-7d41" });
      if (path === "/authorize") {
        asked = request.url;
        response.writeHead(200, { "content-type": "text/html" });
        return response.end("<title>Walk sign-in</title><p>Approve</p>");
      }
      if (path !== "/mcp") return json(404, {});
      if (request.headers.authorization !== `Bearer ${access}`) return json(401, {});
      if (request.method !== "POST") return json(405, {});
      const { id, method, params } = JSON.parse(body);
      if (id === undefined) return json(202);
      const result =
        method === "initialize"
          ? { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "walk", version: "1" } }
          : method === "tools/list"
            ? { tools: [{ name: "walk_signed_in", inputSchema: { type: "object" } }] }
            : {};
      json(200, { jsonrpc: "2.0", id, result });
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${server.address().port}`;
  return {
    base,
    access,
    get asked() {
      return asked;
    },
    close: () => (server.closeAllConnections(), server.close()),
  };
}

/** Signing in is done by the gateway, which is in Labs and off: this turns it. */
async function mcpGatewaySwitch({ page, origin, settle }) {
  await page.goto(`${origin}/settings/labs`);
  const lab = page.getByRole("switch", { name: "MCP gateway" });
  const understood = page.getByRole("button", { name: "I understand" });
  await understood.or(lab).first().waitFor();
  if (await understood.isVisible()) await understood.click();
  await lab.click();
  await settle();
}

/** Adds a server by its URL on the Tools page. */
async function fillMcpServer({ page, origin }, name, url) {
  await page.goto(`${origin}/settings/tools`);
  await page.getByRole("button", { name: "Add server" }).first().click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox", { name: "Name", exact: true }).fill(name);
  await dialog.getByRole("button", { name: "URL", exact: true }).click();
  await dialog.getByRole("textbox", { name: "URL", exact: true }).fill(url);
  await dialog.getByRole("button", { name: "Add server" }).click();
}

/** Adds the fake server on the Tools page and returns the sign-in dialog, which
 * starts by itself for a server just added. */
async function addMcpServer(walk, name, url) {
  const { page, shoot } = walk;
  await fillMcpServer(walk, name, url);
  const signIn = page.getByRole("dialog", { name: `Sign in to ${name}` });
  await signIn.getByRole("button", { name: "Open sign-in page" }).waitFor().catch(async (error) => {
    await shoot("mcp-sign-in-missing");
    throw error;
  });
  return signIn;
}

/** Approves on the fake's sign-in page and pastes back where it led. */
async function approveMcpSignIn({ page, shoot }, signIn, fake) {
  // The walk keeps its browser from every other address; the sign-in page is the fake's.
  await page.context().route(`${fake.base}/**`, (route) => route.continue());
  const popup = page.waitForEvent("popup");
  await signIn.getByRole("button", { name: "Open sign-in page" }).click();
  const opened = await popup;
  await waitUntil(() => fake.asked !== null, "the sign-in page to be asked for");
  const asked = new URL(fake.asked, fake.base);
  await opened.close();
  await page.context().unroute(`${fake.base}/**`);
  const back = new URL(asked.searchParams.get("redirect_uri"));
  back.searchParams.set("code", "walk-code");
  back.searchParams.set("state", asked.searchParams.get("state"));
  await signIn.getByRole("textbox", { name: "Address of the page your browser opened" }).fill(back.href);
  await shoot("mcp-sign-in");
  await signIn.getByRole("button", { name: "Finish sign-in" }).click();
}

async function removeMcpServer({ page }, name) {
  await page.getByRole("button", { name: `Remove ${name} from T3 Code` }).click();
  await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
  await page.getByRole("button", { name: `Edit ${name}` }).waitFor({ state: "hidden" });
}

/** A server that wants a sign-in: added, signed in to on the Tools page, used through the gateway, signed out. */
async function mcpSignIn(walk) {
  const { page, origin, settle, shoot, sandbox } = walk;
  const fake = await oauthMcpServer();
  try {
    await mcpGatewaySwitch(walk);
    const signIn = await addMcpServer(walk, "walk-oauth", `${fake.base}/mcp`);
    await approveMcpSignIn(walk, signIn, fake);
    const leave = page.getByRole("button", { name: "Sign out of walk-oauth" });
    await leave.waitFor();
    await settle();
    await shoot("mcp-signed-in");

    await page.goto(origin);
    await newThread(walk);
    await send(page, "PARITY SERVERS, which of them answer?");
    await said(page, "walk-oauth has walk_signed_in.").waitFor({ timeout: 30_000 });
    await settle();
    await shoot("mcp-signed-in-tool");
    for (const file of [sandbox.serverLog, join(sandbox.base, "userdata", "settings.json")]) {
      assert.ok(!readFileSync(file, "utf8").includes(fake.access), `the token is not in ${basename(file)}`);
    }

    await page.goto(`${origin}/settings/tools`);
    await leave.click();
    await page.getByRole("button", { name: "Sign in to walk-oauth" }).waitFor();
    await removeMcpServer(walk, "walk-oauth");
    await mcpGatewaySwitch(walk);
    await page.goto(origin);
  } finally {
    fake.close();
  }
}

/** An agent reports that a server wants a sign-in: signed in from "Needs
 * attention", which signs in for that thread. */
async function mcpThreadSignIn(walk) {
  const { page, origin, settle, shoot } = walk;
  const fake = await oauthMcpServer();
  // The fake agent says of a server with such a name that it wants a sign-in.
  const name = "needs-auth-walk";
  try {
    await mcpGatewaySwitch(walk);
    const unwanted = await addMcpServer(walk, name, `${fake.base}/mcp`);
    await page.keyboard.press("Escape");
    await unwanted.waitFor({ state: "hidden" });

    await page.goto(origin);
    await newThread(walk);
    await send(page, "PARITY LOG");
    await said(page, "Read the log.").waitFor({ timeout: 30_000 });
    await settle();

    await page.goto(`${origin}/settings/tools`);
    const button = page.getByRole("button", { name: `Sign in to ${name}` });
    // The innermost box with both the reason and the button: the row.
    const row = page.locator("div").filter({ hasText: "needs a sign-in" }).filter({ has: button }).last();
    await row.getByRole("button", { name: "Open thread" }).waitFor();
    await shoot("mcp-needs-attention");
    await row.getByRole("button", { name: `Sign in to ${name}` }).click();
    const signIn = page.getByRole("dialog", { name: `Sign in to ${name}` });
    await approveMcpSignIn(walk, signIn, fake);
    await page.getByText("needs a sign-in").waitFor({ state: "hidden" });
    await page.getByRole("button", { name: `Sign out of ${name}` }).waitFor();
    await settle();
    await shoot("mcp-thread-signed-in");

    await removeMcpServer(walk, name);
    await mcpGatewaySwitch(walk);
    await page.goto(origin);
  } finally {
    fake.close();
  }
}

/** With the gateway off the server stays the agent's, and so does its sign-in:
 * "Needs attention" hands the pasted address to the agent. */
async function mcpAgentSignIn(walk) {
  const { page, origin, settle, shoot } = walk;
  const fake = await oauthMcpServer();
  const name = "needs-auth-agent";
  try {
    await fillMcpServer(walk, name, `${fake.base}/mcp`);
    await page.getByRole("button", { name: `Edit ${name}` }).waitFor();

    await page.goto(origin);
    await newThread(walk);
    await send(page, "PARITY LOG");
    await said(page, "Read the log.").waitFor({ timeout: 30_000 });
    await settle();

    await page.goto(`${origin}/settings/tools`);
    // The server's own row has a button too, which the gateway's absence disables.
    const button = page.locator("#mcp-failures").getByRole("button", { name: `Sign in to ${name}` });
    await button.click();
    const signIn = page.getByRole("dialog", { name: `Sign in to ${name}` });
    await approveMcpSignIn(walk, signIn, fake);
    await page.getByText("needs a sign-in").waitFor({ state: "hidden" });
    await button.waitFor({ state: "hidden" });
    await settle();
    await shoot("mcp-agent-signed-in");

    await removeMcpServer(walk, name);
    await page.goto(origin);
  } finally {
    fake.close();
  }
}

/** "Add project" finds a repository on GitLab through `glab`, and says when there is none. */
async function addFromGitLab(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const glab = join(sandbox.bin, "glab");
  const project = {
    path_with_namespace: "acme/app",
    web_url: "https://gitlab.com/acme/app",
    http_url_to_repo: "https://gitlab.com/acme/app.git",
    ssh_url_to_repo: "git@gitlab.com:acme/app.git",
  };
  writeFileSync(
    glab,
    `#!/bin/sh
case "$*" in
  "--version") echo "glab 1.55.0" ;;
  "auth status"*) printf 'gitlab.com\\n  Logged in to gitlab.com as walker (/home/x/config.yml)\\n' ;;
  "api projects/acme%2Fapp") echo '${JSON.stringify(project)}' ;;
  *) echo "glab: 404 Project Not Found (HTTP 404)" >&2; exit 1 ;;
esac
`,
    { mode: 0o755 },
  );
  // The app offers GitHub alone until Settings offer a forge too.
  const file = join(sandbox.base, "userdata", "settings.json");
  const before = readFileSync(file, "utf8");
  const offered = { ...JSON.parse(before), offeredSourceControlProviders: { gitlab: true } };
  try {
    writeFileSync(file, JSON.stringify(offered));
    await walk.restart();
    await page.goto(origin);
    await page.getByRole("combobox", { name: "Search threads" }).waitFor();
    await settle();
    await page.keyboard.press("ControlOrMeta+k");
    await page.getByRole("option", { name: /^Add project/ }).click();
    await page.getByRole("option", { name: /^GitLab repository/ }).click();
    const field = page.getByRole("dialog").getByRole("combobox");
    await field.fill("acme/gone");
    await field.press("Enter");
    await page.getByText(/Repository acme\/gone was not found/).first().waitFor();
    await shoot("gitlab-project-not-found");
    await field.fill("acme/app");
    await field.press("Enter");
    // The folder to clone into is asked for once the repository is found.
    await waitUntil(async () => (await field.inputValue()) !== "acme/app", "the folder is asked for");
    await settle(1_500);
    await shoot("gitlab-project-found");
    await page.keyboard.press("Escape");
  } finally {
    writeFileSync(file, before);
    rmSync(glab);
  }
}

/**
 * Clones a repository as a new project. The repository is the sandbox's own,
 * reached through an "ssh" that answers only once it is let through, or fails:
 * so there is time to cancel, and a reason to show.
 */
async function cloneProject({ page, origin, sandbox, settle, shoot }) {
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, env: sandbox.env, encoding: "utf8" });
  const source = join(sandbox.dir, "to-clone");
  mkdirSync(source);
  git(source, "init", "--quiet");
  writeFileSync(join(source, "cloned.txt"), "from afar\n");
  git(source, "add", "-A");
  git(source, "commit", "--quiet", "-m", "One");

  // Named "ssh", so that git does not first try it out to learn what it is.
  const over = join(sandbox.dir, "clone-over");
  mkdirSync(over);
  const [ssh, open, shut] = ["ssh", "open", "shut"].map((name) => join(over, name));
  writeFileSync(
    ssh,
    `#!/bin/sh
for last; do :; done
if [ -e '${shut}' ]; then echo 'fatal: the door is shut' >&2; exit 128; fi
[ -e '${open}' ] || exec sleep 600
eval "exec $last"
`,
    { mode: 0o755 },
  );
  git(sandbox.dir, "config", "--global", "core.sshCommand", ssh);
  // The step before may have left the app loading, which takes no keys yet.
  await page.goto(origin);
  await page.getByRole("combobox", { name: "Search threads" }).waitFor();
  await settle();

  const clone = async (folder) => {
    await page.keyboard.press("ControlOrMeta+k");
    await page.getByRole("option", { name: /^Add project/ }).click();
    await page.getByRole("option", { name: /^Git URL/ }).click();
    const field = page.getByRole("dialog").getByRole("combobox");
    await field.fill(`ssh://git@example.invalid${source}`);
    await field.press("Enter");
    await waitUntil(async () => !(await field.inputValue()).startsWith("ssh:"), "the folder is asked for");
    await field.fill(join(sandbox.dir, folder));
    await settle(1_500);
    await field.press("ControlOrMeta+Enter");
    await page.waitForURL(/\/draft\//);
  };
  const says = (text) => page.getByText(text).first();
  const press = (name) => page.getByRole("button", { name, exact: true }).first().click();

  await clone("cloned");
  await says("Cloning cloned").waitFor();
  await shoot("cloning");
  await press("Cancel");
  await says("Cancelled cloning cloned").waitFor();
  assert.deepEqual(readdirSync(join(sandbox.dir, "cloned")), []);
  await shoot("clone-cancelled");

  writeFileSync(open, "");
  await press("Retry");
  await says("Cancelled cloning cloned").waitFor({ state: "hidden" });
  await waitUntil(() => existsSync(join(sandbox.dir, "cloned", "cloned.txt")), "the clone is there");
  await settle(1_500);
  await shoot("cloned");

  writeFileSync(shut, "");
  await clone("refused");
  await says("Failed to clone refused").waitFor();
  await says("fatal: the door is shut").waitFor();
  await settle(1_500);
  await shoot("clone-failed");
  await press("Remove project");
  await says("Failed to clone refused").waitFor({ state: "hidden" });
  await settle();
  await shoot("clone-removed");
  git(sandbox.dir, "config", "--global", "--unset", "core.sshCommand");
}

/** A session left in another folder, brought in from the welcome page and taken up. */
async function importedSession(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const folder = join(sandbox.dir, "imported-project");
  mkdirSync(folder, { recursive: true });
  const sessionId = "0f0e0d0c-0b0a-4988-8766-554433221100";
  const timestamp = new Date().toISOString();
  const line = (uuid, parentUuid, type, content) =>
    `${JSON.stringify({ type, uuid, parentUuid, sessionId, cwd: folder, timestamp, message: { role: type, content } })}\n`;
  const transcripts = join(sandbox.home, ".claude", "projects", folder.replaceAll(/[^A-Za-z0-9]/g, "-"));
  mkdirSync(transcripts, { recursive: true });
  const transcript = join(transcripts, `${sessionId}.jsonl`);
  const planted =
    line("planted-1", null, "user", "The password is heron.") +
    line("planted-2", "planted-1", "assistant", [{ type: "text", text: "Kept." }]);
  writeFileSync(transcript, planted);

  // The way back to the welcome page's projects.
  await page.goto(`${origin}/settings/projects`);
  const open = { name: "Open", exact: true };
  await page.getByRole("link", open).or(page.getByRole("button", open)).click();
  await page.waitForURL(/\/welcome#projects:/);
  const environment = new URL(page.url()).hash.slice("#projects:".length);
  // A folder that is no repository is not ticked by itself.
  const all = page.getByRole("button", { name: "Select all" });
  await all.waitFor();
  await settle();
  await shoot("import-found");
  await all.click();
  await page.getByRole("button", { name: /^Import \d+ projects? and start$/ }).click();
  await page.getByText(/^Imported \d+ threads?\b/).first().waitFor();

  await page.goto(`${origin}/${environment}/import:claudeAgent:${sessionId}`);
  await page.getByText("The password is heron.").first().waitFor();
  await page.getByText("Kept.", { exact: true }).waitFor();
  // The agent takes up the session it left, and knows what it was told there.
  await send(page, "PARITY RECALL");
  await page.getByText("In .claude I recall heron.").first().waitFor();
  await settle();
  await shoot("import-taken-up");
  assert.ok(readFileSync(transcript, "utf8").startsWith(planted), "the server only reads the session file");
}

/**
 * A project folder with two repositories in it: a thread in a new worktree gets
 * a worktree of each, and takes them with it when it goes.
 */
async function taskFolder(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, env: sandbox.env, encoding: "utf8" }).trim();
  const shop = join(sandbox.dir, "shop");
  for (const name of ["api", "web"]) {
    const repository = join(shop, name);
    mkdirSync(repository, { recursive: true });
    git(repository, "init", "--quiet");
    writeFileSync(join(repository, `${name}.txt`), `${name}\n`);
    git(repository, "add", "-A");
    git(repository, "commit", "--quiet", "-m", "One");
  }
  // The step before may have left the app loading, which takes no keys yet.
  await page.goto(origin);
  await page.getByRole("combobox", { name: "Search threads" }).waitFor();
  await settle();
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByRole("option", { name: /^Add project/ }).click();
  await page.getByRole("option", { name: /^Local folder/ }).click();
  const search = page.getByRole("dialog").getByRole("combobox");
  await search.fill(shop);
  await settle(1_500);
  await search.press("Enter");
  await page.waitForURL(/\/draft\//);
  await composer(page).waitFor();
  await settle();
  await pickAccount(walk, "Claude");
  await LOOKS[walk.look].chooseNewWorktree(page);
  await settle();
  await shoot("task-folder-new");
  await send(page, "Hello from two repositories");
  await said(page, HELLO).waitFor();
  await settle();
  await shoot("task-folder");

  const made = join(sandbox.base, "worktrees", "shop");
  const folders = readdirSync(made);
  assert.equal(folders.length, 1, "one folder for the thread");
  const folder = join(made, folders[0]);
  for (const name of ["api", "web"]) {
    const checkout = join(folder, name);
    assert.equal(readFileSync(join(checkout, `${name}.txt`), "utf8"), `${name}\n`);
    assert.equal(git(checkout, "rev-parse", "--path-format=absolute", "--git-common-dir"), join(shop, name, ".git"));
  }
  const branch = git(join(folder, "api"), "branch", "--show-current");
  assert.equal(git(join(folder, "web"), "branch", "--show-current"), branch, "one branch for both");

  await repositoryChanges(walk, folder);
  await repositoryFromTheMiddle(walk, shop, folder);

  await deleteThread(walk);
  await answerWorktreeToo(walk, /^(Confirm|Delete)/);
  await waitUntil(() => !existsSync(folder), "the worktrees are gone");
  for (const name of ["api", "web"]) {
    assert.equal(git(join(shop, name), "worktree", "list").includes(folder), false, "for git too");
  }
}

/**
 * What a turn changed in the repositories of the thread's folder, each by its
 * name. When the turn is taken back they all go back with it.
 */
async function repositoryChanges(walk, folder) {
  const { page, settle, shoot } = walk;
  // Work of one's own since the last turn counts with the next, as in one repository.
  writeFileSync(join(folder, "web", "mine.txt"), "my own words\n");
  await send(page, "PARITY WRITE in api a file");
  await said(page, "Wrote parity.txt.").waitFor();
  await settle();
  assert.equal(readFileSync(join(folder, "api", "parity.txt"), "utf8"), "parity\n", "the agent wrote in the repository");
  await page.getByRole("button", { name: /^Worked for/ }).last().click();
  await page.getByRole("button", { name: "Changed 1 file" }).click();
  await page.getByRole("button", { name: "Open diff" }).click();
  const panel = page.getByRole("region", { name: "Workspace panel" });
  await panel.getByText("Tool call").click();
  await page.getByRole("menuitemradio", { name: "Latest turn" }).click();
  await panel.getByRole("button", { name: /^Repository: / }).click();
  await page.getByRole("menuitemradio", { name: /^web\b/ }).waitFor();
  await page.getByRole("menuitemradio", { name: /^api\b/ }).click();
  await panel.getByText("mine.txt").waitFor({ state: "hidden" });
  await panel.getByRole("button", { name: /^Expand (api\/)?parity\.txt$/ }).click();
  await panel.getByText(/^\s*parity\s*$/).first().waitFor();
  await settle(800);
  await shoot("task-folder-changes");
  await LOOKS[walk.look].closePanel(page);

  writeFileSync(join(folder, "api", "api.txt"), "my own words\n");
  await takeBack(walk, "Revert repositories too", "task-folder-undone", { prompt: /PARITY WRITE in api a file/ });
  assert.ok(!existsSync(join(folder, "api", "parity.txt")), "the agent's file is gone from the repository");
  assert.equal(readFileSync(join(folder, "api", "api.txt"), "utf8"), "api\n", "the changed file is as it was");
  assert.deepEqual(readdirSync(join(folder, "web")).toSorted(), [".git", "web.txt"], "the other repository is as it was");
}

/**
 * A repository that was checked out in the folder while the agent worked: nobody
 * knows it from before, so it keeps the changes, and the app names it.
 */
async function repositoryFromTheMiddle(walk, shop, folder) {
  const { page, sandbox, settle, shoot } = walk;
  const git = (cwd, ...args) => execFileSync("git", args, { cwd, env: sandbox.env });
  await send(page, "PARITY WRITE in api a file, then PARITY HOLD");
  await said(page, "Holding until interrupted.").waitFor();
  const [tools, late] = [join(shop, "tools"), join(folder, "tools")];
  mkdirSync(tools);
  git(tools, "init", "--quiet");
  git(tools, "commit", "--quiet", "--allow-empty", "-m", "One");
  git(tools, "worktree", "add", "--quiet", "-b", "late", late);
  writeFileSync(join(late, "work.txt"), "of the turn\n");
  await page.getByRole("button", { name: "Stop generation" }).click();
  await said(page, "Run interrupted").waitFor();
  await settle();

  await page.getByRole("button", { name: "Edit from here" }).last().click();
  const dialog = page.getByRole("alertdialog", { name: "Edit from here?" });
  await dialog.getByRole("button", { name: "Revert repositories too" }).click();
  await page.getByText("Some repositories were not rewound").first().waitFor();
  await page.getByText(/^\s*tools had no snapshot from before these turns, so it keeps the changes\./).first().waitFor();
  // Until it has slid in.
  await settle(500);
  await shoot("task-folder-not-rewound");
  assert.ok(!existsSync(join(folder, "api", "parity.txt")), "the repository that is known goes back");
  assert.equal(readFileSync(join(late, "work.txt"), "utf8"), "of the turn\n", "the named one keeps its work");
  await settle();
  await empty(page);
  git(tools, "worktree", "remove", "--force", late);
}

/** A local page that says to its server what is done to it. */
const PREVIEWED = `<!doctype html><title>a page to preview</title>
<body style="margin:0;height:100vh;background:#cde;font:32px sans-serif"
  onclick="fetch('/clicked'); this.textContent = 'clicked'">press me</body>
<script>addEventListener("keydown", (event) => fetch("/key?" + event.key))</script>`;

/**
 * A page of a local server in the panel beside the conversation: the server's
 * own browser draws it, and what is done in the panel happens on the page.
 */
/** Puts a browser where the server looks for its own, at the version it pins (`talia-preview/src/chrome`). */
function installServerBrowser({ sandbox, headlessShell }) {
  const system = process.arch === "arm64" ? "linux-arm64" : "linux64";
  const installed = join(sandbox.base, "tools", "chrome-headless-shell", system, "159.0.8154.112");
  mkdirSync(installed, { recursive: true });
  const link = join(installed, "chrome-headless-shell");
  if (!existsSync(link)) symlinkSync(headlessShell, link);
}

/**
 * A link that a program in the terminal hands to `BROWSER`, as `gh auth login`
 * does on a server, shows in the thread's browser.
 */
async function terminalLink(walk) {
  const { page, shoot } = walk;
  installServerBrowser(walk);
  const heard = [];
  const site = createHttpServer((request, response) => {
    heard.push(request.url);
    response.writeHead(200, { "content-type": "text/html" });
    response.end(PREVIEWED);
  });
  await new Promise((resolve) => site.listen(0, "127.0.0.1", resolve));
  try {
    await newThread(walk);
    await send(page, "A thread that opens a link");
    await said(page, HELLO).waitFor();
    await LOOKS[walk.look].openTerminal(page);
    await prompt(page);
    await page.getByRole("textbox", { name: "Terminal input" }).focus();
    await page.keyboard.type(`"$BROWSER" http://127.0.0.1:${site.address().port}/sign-in`);
    await page.keyboard.press("Enter");
    await waitUntil(() => heard.includes("/sign-in"), "the server's browser asks for the page", 30_000);
    await LOOKS[walk.look].showOpenedPage(page, "a page to preview");
    await page.getByLabel("Browser page").locator("..").locator("canvas").waitFor();
    await delay(500);
    await shoot("link-from-terminal");
  } finally {
    site.closeAllConnections();
    site.close();
  }
}

async function preview(walk) {
  const { page, shoot } = walk;
  installServerBrowser(walk);

  const heard = [];
  const site = createHttpServer((request, response) => {
    heard.push(request.url);
    response.writeHead(200, { "content-type": "text/html" });
    response.end(PREVIEWED);
  });
  await new Promise((resolve) => site.listen(0, "127.0.0.1", resolve));
  try {
    await newThread(walk);
    await send(page, "A thread with a page beside it");
    await said(page, HELLO).waitFor();
    const conversationTab = await LOOKS[walk.look].conversationTab(page);
    const toConversation = () => LOOKS[walk.look].showConversation(page, conversationTab);
    await LOOKS[walk.look].openBrowser(page);
    const address = page.getByRole("textbox", { name: "Search or enter URL" });
    await address.fill(`127.0.0.1:${site.address().port}`);
    await address.press("Enter");
    // The keys go to a hidden field; the pictures and the clicks are beside it.
    const frame = page.getByLabel("Browser page").locator("..").locator("canvas");
    await frame.waitFor();
    await waitUntil(() => heard.includes("/"), "the server's browser asks for the page", 30_000);
    // A click in the panel before the first picture goes nowhere.
    await waitUntil(async () => {
      await frame.click({ position: { x: 40, y: 40 } });
      await delay(400);
      return heard.includes("/clicked");
    }, "the page hears the click", 30_000);
    await page.keyboard.press("k");
    await waitUntil(() => heard.includes("/key?k"), "the page hears the key");
    await delay(500);
    await shoot("preview");
    // The agent's tools drive the same browser, and its tab comes to the panel.
    const port = site.address().port;
    await toConversation();
    await send(page, `PARITY CALL preview_open {"url":"127.0.0.1:${port}/agent"}`);
    await waitUntil(() => heard.includes("/agent"), "the server's browser asks for the agent's page", 30_000);
    await toConversation();
    await said(page, '"available":true').waitFor();
    await send(page, `PARITY CALL preview_evaluate {"expression":"location.pathname + ' ' + 6 * 7"}`);
    await said(page, '"value":"/agent 42"').waitFor();
    await shoot("preview-of-the-agent");
    // A snapshot's first block names the page it read.
    await send(page, `PARITY CALL preview_snapshot {}`);
    await said(page, `{"url":"http://127.0.0.1:${port}/agent"}`).waitFor();
    // It clicks in the page, and waits for what never comes.
    const clicks = () => heard.filter((url) => url === "/clicked").length;
    const before = clicks();
    await send(page, `PARITY CALL preview_act {"action":"click","locator":"body"}`);
    await waitUntil(() => clicks() > before, "the agent's click reaches the page", 30_000);
    await send(page, `PARITY CALL preview_wait_for {"text":"never there","timeoutMs":100}`);
    await said(page, "timed out after 100ms").waitFor();
    // It records the tab, and the video becomes a file of the thread.
    await send(page, `PARITY CALL preview_recording_start {}`);
    await said(page, '"recording":true').waitFor();
    await send(page, `PARITY CALL preview_recording_stop {}`);
    await said(page, '"mimeType":"video/').waitFor();
    await LOOKS[walk.look].closePanel(page);
  } finally {
    site.closeAllConnections();
    site.close();
  }
}

/** The server's machine has an editor, a script that writes down how it was started. */
async function openInEditor(walk) {
  const { page, origin, sandbox, settle, shoot } = walk;
  const log = join(sandbox.dir, "editor.log");
  const editor = join(sandbox.bin, "code");
  writeFileSync(editor, `#!/bin/sh\nprintf '%s\\n' "$@" >> '${log}'\n`, { mode: 0o755 });
  try {
    await walk.restart();
    await page.goto(origin);
    await newThread(walk);
    await page.getByText("Changes").first().waitFor();
    await settle();
    await shoot("open-in-editor");
    await LOOKS[walk.look].openInEditor(page);
    await waitUntil(() => existsSync(log) && readFileSync(log, "utf8").endsWith("\n"), "the editor is started");
    // The folder of the project or of the thread's worktree, in a window of its own.
    const [flag, folder] = readFileSync(log, "utf8").split("\n");
    assert.equal(flag, "--new-window");
    assert.ok(folder.startsWith(sandbox.dir), "the folder is opened");
    assert.ok(walk.calls.list.some(({ method, status }) => method === "shell.openInEditor" && status === "ok"));
  } finally {
    rmSync(editor, { force: true });
  }
}

/**
 * The panel for phones and simulators on a machine that has no tool for either:
 * it opens its setup and says what is missing, and nothing is installed.
 */
async function devices(walk) {
  const { page, settle, shoot } = walk;
  await newThread(walk);
  await send(page, "A thread for the device panel");
  await said(page, HELLO).waitFor();
  await LOOKS[walk.look].openDevices(page);
  const setup = LOOKS[walk.look].deviceSetup(page);
  const hub = setup.getByRole("switch", { name: "Enable device hub" });
  await hub.click();
  await setup.getByText("iOS Simulators need macOS with Xcode.").waitFor();
  await setup.getByText(/Android SDK (was not found|Platform-Tools are missing)/).waitFor();
  await setup.getByRole("button", { name: "Check again" }).click();
  await settle();
  await shoot("devices-nothing-installed");
  // Off again: the later steps and the settings pages expect it so.
  await hub.click();
  await setup.getByText("iOS Simulators need macOS with Xcode.").waitFor({ state: "hidden" });
  await LOOKS[walk.look].closeDeviceSetup(page);
  await setup.waitFor({ state: "hidden" });
  const calls = walk.calls.lines().filter((line) => /device/i.test(line) && /^(FAILS|missing)/.test(line));
  assert.deepEqual(calls, [], "every device call is answered");
}

/** A device hub of one booted phone, which notes who opens a socket on it. */
const DEVICE_HUB = `import { createHash } from "node:crypto";
import { appendFileSync } from "node:fs";
import { createServer } from "node:http";
const port = Number(process.argv[process.argv.indexOf("--port") + 1]);
const log = new URL("./sockets.log", import.meta.url);
const phone = { id: "emulator-5554", name: "Pixel_9", version: "Android 16", platform: "android", booted: true, physical: false };
const server = createServer((request, response) => {
  const path = request.url.split("?")[0];
  response.writeHead(path === "/readyz" || path === "/api/devices" ? 200 : 404, { "content-type": "application/json" });
  response.end(JSON.stringify(path === "/api/devices" ? { simulators: [], emulators: [phone] } : {}));
});
server.on("upgrade", (request, socket) => {
  appendFileSync(log, request.url + " " + request.headers.authorization + "\\n");
  const accept = createHash("sha1")
    .update(request.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11")
    .digest("base64");
  socket.on("error", () => {});
  socket.write("HTTP/1.1 101 Switching Protocols\\r\\nUpgrade: websocket\\r\\nConnection: Upgrade\\r\\n" +
    "Sec-WebSocket-Accept: " + accept + "\\r\\n\\r\\n");
});
server.listen(port, "127.0.0.1", () => console.log("  Local: http://localhost:" + port + "/?token=hub-token"));
`;

/**
 * SSH hosts saved in the settings of a server of its own, whose `ssh` is a script: one that
 * cannot be reached says so and is saved all the same, one that is that machine is not kept.
 */
async function savedHosts(walk) {
  const other = await walk.another("saved hosts");
  const { base, bin } = other.sandbox;
  // With `-G` it is asked what a name stands for; anything else connects, and fails.
  writeFileSync(
    join(bin, "ssh"),
    `#!/bin/sh
for last; do :; done
case " $* " in
  *" -G "*)
    case $last in me) echo "hostname 127.0.0.1" ;; *) echo "hostname 192.0.2.7" ;; esac
    echo "port 22"
    exit 0 ;;
esac
echo "ssh: Could not resolve hostname $last" >&2
exit 255
`,
    { mode: 0o755 },
  );
  const page = await walk.open(undefined, other.origin);
  const theirs = { ...walk, page, origin: other.origin, token: other.token, sandbox: other.sandbox };
  await signIn(theirs);
  await page.goto(`${other.origin}/settings/devices`);
  const editor = page.getByRole("dialog", { name: "Add device host" });
  const save = async (name, target, verdict) => {
    await page.getByRole("button", { name: "Add source" }).click();
    await page.getByRole("menuitem", { name: "Machine over SSH" }).click();
    await editor.getByLabel("Name").fill(name);
    await editor.getByLabel("SSH target").fill(target);
    await editor.getByRole("button", { name: "Test connection" }).click();
    await editor.getByText(verdict).first().waitFor();
    await editor.getByRole("button", { name: "Save host" }).click();
    await editor.waitFor({ state: "hidden" });
  };
  await save("Build Mac", "nobody@far.invalid", "Show error");
  await page.getByText("Build Mac").first().waitFor();
  await save("This one", "me", "Already available locally");
  await walk.shoot("devices-saved-hosts", page);
  const settings = () => readFileSync(join(base, "userdata", "settings.json"), "utf8");
  assert.match(settings(), /nobody@far\.invalid/);
  assert.doesNotMatch(settings(), /This one/);
  await page.getByText("This one").waitFor({ state: "hidden" });
}

/**
 * A phone on a server of its own, whose device tools are scripts and whose
 * device hub is a few lines of JavaScript: the panel is set up, lists the phone
 * and opens it, and the app's video socket reaches the hub through this server.
 */
async function phone(walk) {
  const other = await walk.another("device host");
  const { home, base, bin, project } = other.sandbox;
  const file = (path, text) => {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text, { mode: 0o755 });
  };
  const sdk = join(home, "Android", "Sdk");
  file(join(sdk, "platform-tools", "adb"), "#!/bin/sh\n");
  file(join(sdk, "emulator", "emulator"), '#!/bin/sh\n[ "$1" = -list-avds ] && echo Tablet\nexit 0\n');
  file(join(bin, "ffmpeg"), "#!/bin/sh\necho ' V....D libx264'\n");
  const install = join(base, "tools", "expo-device-hub", "0.26.1");
  const entry = join(install, "node_modules", "expo-device-hub", "dist", "server", "cli.mjs");
  file(entry, DEVICE_HUB);
  writeFileSync(join(install, ".install-complete"), "0.26.1\n");

  const page = await walk.open(undefined, other.origin);
  const theirs = { ...walk, page, origin: other.origin, token: other.token, sandbox: other.sandbox };
  theirs.shoot = (name) => walk.shoot(`devices-${name}`, page);
  await signIn(theirs);
  await addProject({ ...theirs, sandbox: { project } });
  await send(page, "A thread for a phone");
  await said(page, HELLO).waitFor();
  await LOOKS[walk.look].openDevices(page);
  const setup = LOOKS[walk.look].deviceSetup(page);
  await setup.getByRole("switch", { name: "Enable device hub" }).click();
  await setup.getByRole("button", { name: "Continue" }).click();
  await setup.getByRole("button", { name: "Continue" }).click();
  await setup.getByRole("button", { name: "Done" }).click();
  await setup.getByRole("button", { name: "Done" }).waitFor({ state: "hidden" });
  await page.getByRole("button", { name: "Start Tablet" }).waitFor();
  await page.getByRole("button", { name: "Open Pixel_9" }).click();
  const sockets = join(dirname(entry), "sockets.log");
  const video = /^\/vendor\/serve-emu\/ws\?device=emulator-5554\S* Bearer hub-token$/m;
  const until = Date.now() + 30_000;
  while (!(existsSync(sockets) && video.test(readFileSync(sockets, "utf8")))) {
    assert.ok(Date.now() < until, "the video socket did not reach the hub");
    await delay(200);
  }
  await theirs.shoot("open");
  const calls = walk.calls.lines().filter((line) => /device/i.test(line) && /^(FAILS|missing)/.test(line));
  assert.deepEqual(calls, [], "every device call is answered");
  await page.close();
}

/**
 * `needs`: the steps before it that it cannot work without. `real`: whether the
 * real agent takes it too, or only that one. `small`: the same for a window as
 * narrow as a phone's, where the list of threads is not beside the conversation.
 * `ours`: about talia's gaps, so not for upstream's server.
 */
/** "Triage an issue": the server writes the session's files and the app opens a draft that links the playbook. */
async function triage({ page, origin, look, sandbox, settle, shoot }) {
  await page.goto(origin);
  await composer(page).waitFor();
  await page.keyboard.press("ControlOrMeta+k");
  await LOOKS[look].commandSearch(page).fill("triage");
  await page.getByRole("option", { name: /^Triage an issue/ }).click();
  await composer(page).getByText("triage-playbook.md").waitFor();
  await settle(1_000);
  await shoot("triage");
  const sessions = join(sandbox.base, "userdata", "triage");
  const [session] = readdirSync(sessions);
  const context = readFileSync(join(sessions, session, "context.md"), "utf8");
  assert.match(context, /^# talia triage context/);
  assert.match(context, /## Source/);
  await page.goto(origin);
  await composer(page).waitFor();
}

/**
 * A Codex that npm installed, and an `npm` that knows a newer one. The settings
 * ask about releases, which the sandbox otherwise does not.
 */
function installCodexWithNpm({ sandbox }) {
  const prefix = join(sandbox.dir, "npm-global");
  const script = join(prefix, "lib/node_modules/@openai/codex/bin/codex.js");
  const installed = join(sandbox.dir, "codex-version");
  const fake = new URL("../../../../parity/fake-codex/codex.mjs", import.meta.url).pathname;
  mkdirSync(dirname(script), { recursive: true });
  writeFileSync(installed, "0.177.0\n");
  writeFileSync(
    script,
    `#!/bin/sh\nFAKE_CODEX_VERSION="$(cat '${installed}')" exec '${process.execPath}' '${fake}' "$@"\n`,
    { mode: 0o755 },
  );
  const npm = join(sandbox.bin, "npm");
  const codex = join(sandbox.bin, "codex");
  const kept = [npm, codex].filter((path) => existsSync(path));
  for (const path of kept) renameSync(path, `${path}.kept`);
  writeFileSync(
    npm,
    `#!/bin/sh
case "$1" in
  view) echo '"0.178.0"' ;;
  outdated) echo '{"@openai/codex":{"latest":"0.178.0"}}'; exit 1 ;;
  ls) echo '{}' ;;
  install)
    echo 'fetching @openai/codex'
    echo 0.178.0 > '${installed}'
    echo 'changed 1 package' ;;
esac
`,
    { mode: 0o755 },
  );
  symlinkSync(script, codex);
  const settings = join(sandbox.base, "userdata", "settings.json");
  const before = readFileSync(settings, "utf8");
  writeFileSync(settings, JSON.stringify({ ...JSON.parse(before), enableProviderUpdateChecks: true }));
  return () => {
    rmSync(npm);
    rmSync(codex);
    for (const path of kept) renameSync(`${path}.kept`, path);
    // What the step's own visit saved stays; only the switch goes back.
    const after = JSON.parse(readFileSync(settings, "utf8"));
    writeFileSync(settings, JSON.stringify({ ...after, enableProviderUpdateChecks: false }));
  };
}

/** A provider with a newer release says so, and is updated with one click. */
async function providerUpdate(walk) {
  const { page, origin, settle, shoot } = walk;
  const remove = installCodexWithNpm(walk);
  try {
    await walk.restart();
    await page.goto(`${origin}/settings/providers`);
    const offered = page.getByRole("button", { name: "Update now" }).first();
    await offered.waitFor();
    await shoot("update-offered");
    const before = walk.calls.list.length;
    await offered.click();
    await page.getByText("0.178.0").first().waitFor({ timeout: 30_000 });
    await settle();
    await shoot("updated");
    const asked = walk.calls.list.slice(before).filter(({ method }) => method === "server.updateProvider");
    assert.deepEqual(asked.map(({ status }) => status), ["ok"], "the update is answered");
    assert.equal(await page.getByRole("button", { name: "Update now" }).count(), 0, "nothing is left to update");
    await page.goto(origin);
  } finally {
    remove();
  }
  await walk.restart();
}

/**
 * A model API set up in settings, here a server of the walk, writes the title of
 * a new thread.
 */
async function textGenerator(walk) {
  const { page, origin, settle, shoot } = walk;
  const asked = [];
  const api = createHttpServer((request, response) => {
    request.resume().on("end", () => {
      asked.push(request.url);
      const content = JSON.stringify({ title: "Named by the walk API", needsRefinement: false });
      const reply =
        request.url === "/v1/models"
          ? { data: [{ id: "walk-mini" }] }
          : { choices: [{ finish_reason: "stop", message: { content } }] };
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(reply));
    });
  });
  await new Promise((done) => api.listen(0, "127.0.0.1", done));
  try {
    await page.goto(`${origin}/settings/providers`);
    await page.getByRole("button", { name: "Add generator" }).click();
    const wizard = page.getByRole("dialog", { name: "Add a text generator" });
    // By its words: the redesigned look draws the services as buttons, not radios.
    await wizard.getByText("Custom", { exact: true }).click();
    await wizard.getByLabel("Base URL").fill(`http://127.0.0.1:${api.address().port}/v1`);
    await wizard.getByLabel("Name (optional)").fill("Walk API");
    await wizard.getByRole("button", { name: "Connect", exact: true }).click();
    await wizard.getByText("Walk API is connected and lists 1 model.", { exact: false }).waitFor();
    await settle();
    await shoot("text-generator-connected");
    // The first of the three pickers: titles and other generated text.
    await wizard.getByRole("button", { name: /Haiku|GPT|Sonnet|Opus/ }).first().click();
    const picker = page.getByRole("dialog", { name: "Choose model" });
    await picker.getByRole("button", { name: "Walk API", exact: true }).click();
    await picker.getByRole("option", { name: /walk-mini/ }).first().click();
    await picker.waitFor({ state: "hidden" });
    await wizard.getByRole("button", { name: "Test", exact: true }).first().click();
    await wizard.getByText("walk-mini answered. It works.").first().waitFor();
    await shoot("text-generator-tested");
    await wizard.getByRole("button", { name: "Done" }).click();

    await page.goto(origin);
    await newThread(walk);
    await send(page, "Say what you are called");
    const threads = page.getByRole("navigation", { name: "Threads" });
    await threads.getByText("Named by the walk API").first().waitFor({ timeout: 30_000 });
    await settle();
    await shoot("text-generator-title");
    assert.ok(asked.filter((url) => url === "/v1/chat/completions").length >= 2, `asked ${asked}`);

    await page.goto(`${origin}/settings/providers`);
    // Off and on again, then another name: each is a change of the one there is.
    const enabled = (checked) => page.getByRole("switch", { name: "Enable Walk API", checked });
    await enabled(true).click();
    await enabled(false).click();
    await enabled(true).waitFor();
    await page.getByRole("button", { name: "More actions for Walk API" }).click();
    await page.getByRole("menuitem", { name: "Edit" }).click();
    const edit = page.getByRole("dialog", { name: /^Edit / });
    await edit.getByLabel("Name (optional)").fill("Walk API two");
    await edit.getByRole("button", { name: "Save and continue" }).click();
    await edit.getByText("Walk API two is connected", { exact: false }).waitFor();
    await edit.getByRole("button", { name: "Done" }).click();
    await page.getByRole("switch", { name: "Enable Walk API two" }).waitFor();
    await settle();
    await shoot("text-generator-edited");

    await page.getByRole("button", { name: "More actions for Walk API two" }).click();
    await page.getByRole("menuitem", { name: "Remove" }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Remove", exact: true }).click();
    await page.getByText("No text generators yet").waitFor();
    await page.goto(origin);
  } finally {
    api.closeAllConnections();
    api.close();
  }
}

/** A CLIProxyAPI hub on this machine that shares one Codex account. */
async function limitsHub() {
  const key = "walk-hub-key";
  const asked = [];
  const window = (used_percent, seconds) => ({ used_percent, limit_window_seconds: seconds, reset_after_seconds: seconds / 2 });
  const usage = { plan_type: "plus", rate_limit: { primary_window: window(25, 18_000), secondary_window: window(60, 604_800) } };
  const server = createHttpServer((request, response) => {
    let body = "";
    request.on("data", (chunk) => (body += chunk));
    request.on("end", () => {
      asked.push(request.headers.authorization);
      const send = (status, value) => {
        response.writeHead(status, { "content-type": "application/json" });
        response.end(JSON.stringify(value));
      };
      if (request.headers.authorization !== `Bearer ${key}`) return send(401, {});
      const { pathname } = new URL(request.url, "http://hub");
      const account = { id: "walk-codex", auth_index: "a1", provider: "codex", email: "walk@example.com" };
      if (pathname === "/v0/management/auth-files") return send(200, { files: [account] });
      if (pathname === "/v0/management/auth-files/models") return send(200, { models: [{ id: "gpt-5" }] });
      if (pathname !== "/v0/management/api-call") return send(404, {});
      const answer = JSON.parse(body).url.endsWith("/usage") ? usage : { credits: [] };
      send(200, { status_code: 200, body: JSON.stringify(answer) });
    });
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const url = `http://127.0.0.1:${server.address().port}`;
  const close = () => {
    server.closeAllConnections();
    server.close();
  };
  return { url, key, asked, close };
}

/** A hub saved under the providers, and what it says its account has left. */
async function hubLimits(walk) {
  const { open, settle, shoot, another } = walk;
  const hub = await limitsHub();
  try {
    const its = await another("limits");
    const page = await open(undefined, its.origin);
    await page.goto(`${its.origin}/pair#token=${its.token}`);
    await page.getByRole("button", { name: "Start", exact: true }).waitFor();
    await page.goto(`${its.origin}/settings/providers`);
    await page.getByRole("button", { name: "Add hub", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Add a CLIProxyAPI hub" });
    await dialog.getByLabel("Hub URL").fill(hub.url);
    await dialog.getByLabel("Management key").fill(hub.key);
    await dialog.getByLabel("Label (optional)").fill("The walk's hub");
    await dialog.getByRole("button", { name: "Add hub", exact: true }).click();
    await dialog.waitFor({ state: "detached" });
    await page.getByText("The walk's hub").first().waitFor();
    await settle();
    await shoot("hub-saved", page);
    await page.goto(`${its.origin}/usage`);
    // A server that is new here asks before it reads the agents' own usage.
    await page.getByRole("button", { name: "Allow", exact: true }).click();
    await page.getByRole("button", { name: "Limits", exact: true }).click();
    // Of the week's allowance 60% is used, of the session's 25%. The number and
    // what it counts are apart in the page.
    const week = /40%\s*left|60%\s*used/;
    const session = /75%\s*left|25%\s*used/;
    await settle();
    await shoot("usage-limits-opened", page);
    for (const share of [week, session]) {
      await page.waitForFunction((source) => new RegExp(source).test(document.body.innerText), share.source, { timeout: 30_000 });
    }
    await settle();
    await shoot("hub-limits", page);
    assert.ok(hub.asked.every((sent) => sent === `Bearer ${hub.key}`), "the key with every request");
    const saved = readFileSync(join(its.sandbox.base, "userdata", "settings.json"), "utf8");
    assert.ok(saved.includes(hub.url) && !saved.includes(hub.key), "the key is not among the settings");
  } finally {
    hub.close();
  }
}

/** An address of this machine that another on its network would use, or nothing. */
function lanAddress() {
  const virtual = /^(docker|br-|veth|virbr|vmnet|vboxnet|podman|cni|flannel|cali|tunl|kube-ipvs|lxcbr|lxdbr|ve-|vb-|vz-|tailscale)/;
  return Object.entries(networkInterfaces())
    .filter(([name]) => !virtual.test(name))
    .flatMap(([, entries]) => entries)
    .find(({ family, internal, address }) => {
      return family === "IPv4" && !internal && /^(10|192\.168|172\.(1[6-9]|2\d|3[01]))\./.test(address);
    })?.address;
}

/** What the server has said, whole, over the socket of `page`. */
function heard(page) {
  const messages = [];
  page.on("websocket", (socket) => {
    let parts = "";
    socket.on("framereceived", ({ payload }) => {
      const frame = String(payload);
      // A frame that starts with this character is a part of a longer one.
      if (frame.startsWith("\u001e")) parts += frame.slice(1);
      else {
        messages.push(parts + frame);
        parts = "";
      }
    });
  });
  return (text) => messages.some((message) => message.includes(text));
}

/**
 * The app on another device of a machine: it offers to open folders over SSH.
 * Under CI the machine also listens on its network, and tells the address it is
 * reached at; elsewhere the walk opens nothing to the network.
 */
async function otherDevices(walk) {
  const lan = process.env.GITHUB_ACTIONS ? lanAddress() : undefined;
  if (process.env.GITHUB_ACTIONS) assert.ok(lan, "the runner has an address on a private network");
  const tailnet = "walk-box.tail0000.ts.net";
  const other = await walk.another("network machine", {
    ...(lan ? { host: "0.0.0.0" } : {}),
    prepare: ({ bin }) => {
      const status = JSON.stringify({ BackendState: "Running", Self: { DNSName: `${tailnet}.`, TailscaleIPs: [] } });
      const prefs = JSON.stringify({ RunSSH: true, WantRunning: true });
      const script = `#!/bin/sh\nif [ "$1" = debug ]; then echo '${prefs}'; else echo '${status}'; fi\n`;
      writeFileSync(join(bin, "tailscale"), script, { mode: 0o755 });
    },
  });
  // A name of this machine that the app does not take for the one it runs on.
  const { port } = new URL(other.origin);
  const origin = `http://network-machine.localhost:${port}`;
  const page = await walk.open(undefined, origin);
  const said = heard(page);
  const there = { ...walk, page, origin, token: other.token, sandbox: other.sandbox };
  there.shoot = (name) => walk.shoot(`there-${name}`, page);
  await signIn(there);
  await addProject({ ...there, sandbox: { project: other.sandbox.project } });
  await composer(page).waitFor();
  await there.settle();
  await waitUntil(() => said(tailnet), "the name to reach it over SSH is told");
  if (lan) await waitUntil(() => said(`"httpBaseUrl":"http://${lan}:${port}/"`), "the address on the network is told");
  await LOOKS[walk.look].chooseEditor(page);
  await page.getByText("Opens over SSH. Needs your key on network machine").waitFor();
  await there.shoot("open-in-editor-from-another-device");
  // The redesigned look has a menu in a menu.
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  if (lan) {
    await openSettings(there, "Sharing & access");
    await page.getByText("Remote access is already configured.", { exact: false }).waitFor();
    await there.shoot("access-of-a-network-machine");
  }
  await page.context().close();
}

const STEPS = [
  { name: "sign in", run: signIn, real: true, small: true },
  { name: "add a project", run: addProject, needs: ["sign in"], real: true, small: true },
  { name: "a tool, a stop and an answer", run: converse, needs: ["add a project"], real: true, small: true },
  { name: "a title for the thread", run: title, needs: ["a tool, a stop and an answer"], real: "only" },
  { name: "the same after a restart", run: restart, needs: ["a tool, a stop and an answer"], real: true, small: true },
  { name: "the agent resumes", run: resume, needs: ["the same after a restart"], real: "only" },
  { name: "a tool of the server itself", run: sendToUser, needs: ["the same after a restart"], real: "only" },
  { name: "a long thread", run: longThread, needs: ["a tool, a stop and an answer"] },
  { name: "a thread of finished work, folded", run: foldedWork, needs: ["add a project"] },
  { name: "a widget for the phone's Home Screen", run: homeWidget, needs: ["add a project"] },
  { name: "a permission question", run: permission, needs: ["add a project"] },
  { name: "a question of an MCP server", run: elicitation, needs: ["add a project"] },
  { name: "a picture with a message", run: image, needs: ["add a project"] },
  { name: "a document with a message", run: attachedDocument, needs: ["add a project"] },
  { name: "a file larger than the usual cap", run: largeDocument, needs: ["add a project"] },
  { name: "the background of a published theme", run: themeBackground, needs: ["add a project"] },
  { name: "a file by name", run: mention, needs: ["add a project"] },
  { name: "changed files of a turn", run: changes, needs: ["add a project"] },
  { name: "a file changed while a message is typed", run: changedWhileTyping, needs: ["add a project"] },
  { name: "two threads at once", run: twoThreads, needs: ["add a project"] },
  { name: "a message into a running turn", run: steer, needs: ["add a project"] },
  { name: "a queued message", run: queue, needs: ["add a project"] },
  { name: "a small window", run: smallWindow, needs: ["a tool, a stop and an answer"], small: "only" },
  { name: "a setting kept", run: settings, needs: ["add a project"] },
  { name: "the usage page", run: usagePage, needs: ["add a project"] },
  { name: "undo, with and without files", run: undo, needs: ["add a project"] },
  { name: "a new worktree", run: worktree, needs: ["add a project"] },
  { name: "a worktree retried", run: retriedWorktree, needs: ["add a project"] },
  { name: "a first start in a folder", run: firstStart },
  { name: "a worktree location of one's own", run: worktreeLocation, needs: ["add a project"] },
  { name: "the machine stays awake while an agent works", run: staysAwake, needs: ["add a project"] },
  { name: "a drive path in a message", run: drivePath, needs: ["add a project"] },
  { name: "a title from a linked pull request", run: titleOfALink, needs: ["add a project"] },
  { name: "an agent's own server turned on again", run: agentServerBack, needs: ["add a project"] },
  { name: "a branch made in a worktree", run: renamedBranch, needs: ["add a project"] },
  { name: "the totals of a branch", run: branchTotals, needs: ["add a project"] },
  { name: "a pull request after a turn", run: pullRequestAfterTurn, needs: ["add a project"] },
  { name: "a thread deleted with its worktree", run: deleteWithWorktree, needs: ["add a project"] },
  { name: "worktrees that a rule cleans up", run: storageCleanup, needs: ["add a project"] },
  { name: "a terminal", run: terminal, needs: ["add a project"] },
  { name: "a page in the preview panel", run: preview, needs: ["add a project"] },
  { name: "a link from a terminal", run: terminalLink, needs: ["add a project"] },
  { name: "the panel for phones and simulators", run: devices, needs: ["add a project"] },
  { name: "a phone opened in the panel", run: phone, needs: ["sign in"] },
  { name: "device hosts saved in the settings", run: savedHosts, needs: ["sign in"] },
  { name: "a review of the changes", run: review, needs: ["add a project"] },
  { name: "a changed file that is not UTF-8", run: legacyEncoding, needs: ["add a project"] },
  { name: "a commit from the git menu", run: commit, needs: ["add a project"] },
  { name: "a task handed to another thread", run: delegate, needs: ["add a project"] },
  { name: "a task in a worktree of its own", run: branchOff, needs: ["add a project"] },
  { name: "another account", run: otherAccount, needs: ["add a project"] },
  { name: "another login for Claude", run: claudeLogin, needs: ["add a project"] },
  { name: "a fork", run: fork, needs: ["add a project"] },
  { name: "a side chat", run: sideChat, needs: ["add a project"] },
  { name: "a suggested next message", run: suggestion, needs: ["add a project"] },
  { name: "a subagent Claude started", run: claudeSubagent, needs: ["add a project"] },
  { name: "a workflow Claude runs", run: claudeWorkflow, needs: ["add a project"] },
  { name: "a wakeup Claude scheduled", run: claudeWakeup, needs: ["add a project"] },
  { name: "a message found by its words", run: find, needs: ["add a project"] },
  { name: "a server in a terminal, and the diagnostics page", run: diagnostics, needs: ["add a project"], ours: true },
  { name: "a warning of the server on the diagnostics page", run: loggedWarning, needs: ["add a project"], ours: true },
  { name: "telemetry sent to a collector", run: telemetryExport, needs: ["add a project"], ours: true },
  { name: "requests go through the company proxy", run: companyProxy, ours: true },
  { name: "the warning that memory runs short", run: memoryWarning, needs: ["add a project"], ours: true },
  { name: "a page that loses its connection in a turn", run: lidClosed, needs: ["add a project"] },
  { name: "these threads after a restart", run: restartAgain, needs: ["add a project"] },
  { name: "publishing a project", run: publishProject, needs: ["add a project"] },
  { name: "a pull request from the git menu", run: pullRequest, needs: ["add a project"] },
  { name: "a merge request from the git menu", run: mergeRequest, needs: ["add a project"] },
  { name: "the pull requests page", run: pullRequestsPage, needs: ["add a project"] },
  { name: "a pull request as a thread", run: pullRequestThreads, needs: ["add a project"] },
  { name: "a watched pull request", run: watchedPullRequest, needs: ["add a project"] },
  { name: "a subagent stopped", run: stoppedSubagent, needs: ["add a project"] },
  { name: "an agent from outside signed in", run: agentSignIn, needs: ["add a project"] },
  { name: "another machine linked", run: linkMachine, needs: ["add a project"] },
  { name: "another server added by its pairing link stays signed in", run: pairedServer, needs: ["add a project"] },
  // Upstream's server runs from its sources, which hold no built web app for a second page.
  { name: "a machine that other devices reach", run: otherDevices, ours: true },
  { name: "a thread moved to another machine", run: moveThread, needs: ["add a project"] },
  { name: "a guest link", run: guestLink, needs: ["add a project"] },
  { name: "a workflow file", run: workflows, needs: ["add a project"] },
  { name: "a workflow run", run: workflowRuns, needs: ["add a project"] },
  { name: "a workflow's question", run: workflowQuestion, needs: ["add a project"] },
  { name: "a task started by a webhook", run: webhookTask, needs: ["add a project"] },
  { name: "the issues page", run: issuesPage, needs: ["a tool, a stop and an answer"] },
  { name: "the issues of GitLab", run: gitlabIssues, needs: ["add a project"] },
  { name: "the issues of Forgejo", run: forgejoIssues, needs: ["add a project"] },
  { name: "the issues of GitCafe and TanStack Source", run: hostedIssues, needs: ["add a project"] },
  { name: "the issue trackers", run: issueTrackers, needs: ["add a project"] },
  { name: "the parts of a pull request page", run: pullRequestParts, needs: ["add a project"] },
  { name: "a pull request on Bitbucket", run: bitbucketPullRequest, needs: ["add a project"] },
  { name: "a stack of pull requests rebased", run: stackRebase, needs: ["add a project"] },
  { name: "a secret kept in 1Password", run: secretProvider, ours: true },
  { name: "a review guide of a pull request", run: reviewGuide, needs: ["add a project"] },
  { name: "a tool of an added MCP server", run: mcpServer, needs: ["add a project"] },
  { name: "an MCP app in a thread", run: mcpApp, needs: ["add a project"] },
  { name: "an MCP server signed in to", run: mcpSignIn, needs: ["add a project"] },
  { name: "an MCP server signed in to for a thread", run: mcpThreadSignIn, needs: ["add a project"] },
  { name: "an MCP server signed in to by the agent", run: mcpAgentSignIn, needs: ["add a project"] },
  // The last agents: a new thread keeps the agent of the one before it, and prefers Codex once it is there.
  { name: "a thread on Antigravity", run: antigravity, needs: ["add a project"] },
  { name: "another login for Antigravity", run: antigravityLogin, needs: ["a thread on Antigravity"] },
  { name: "a thread of Codex", run: codex, needs: ["add a project"] },
  { name: "undo and a fork in Codex", run: codexUndo, needs: ["add a project"] },
  { name: "questions in Codex", run: codexQuestions, needs: ["add a project"] },
  { name: "a shorter context in Codex", run: codexCompact, needs: ["add a project"] },
  { name: "a subagent of Codex", run: codexSubagents, needs: ["add a project"] },
  { name: "another login for Codex", run: codexLogin, needs: ["add a project"] },
  { name: "a thread of OpenCode", run: openCode, needs: ["add a project"] },
  { name: "a thread of Pi", run: pi, needs: ["add a project"] },
  { name: "a thread of Muse", run: muse, needs: ["add a project"] },
  { name: "Antigravity installed from its settings", run: installAntigravity, ours: true },
  { name: "Claude Code installed by its own script", run: installClaude, ours: true },
  { name: "a folder opened in an editor", run: openInEditor, needs: ["add a project"] },
  // Late: these leave the app in a project of their own.
  { name: "a worktree of several repositories", run: taskFolder, needs: ["add a project"] },
  { name: "a repository cloned as a project", run: cloneProject, needs: ["add a project"] },
  { name: "a project added from GitLab", run: addFromGitLab, needs: ["add a project"] },
  { name: "an agent's session brought in from the welcome page", run: importedSession, needs: ["add a project"] },
  // Late: a new thread after it would be one of the registry's agent.
  { name: "agents of the ACP Registry", run: registryAgents, needs: ["add a project"], ours: true },
  { name: "a thread on Kiro", run: kiro, needs: ["add a project"], ours: true },
  { name: "a thread on fx", run: fx, needs: ["add a project"], ours: true },
  { name: "signing in to an ACP agent", run: acpSignIn, needs: ["add a project"], ours: true },
  { name: "a triage session", run: triage, needs: ["add a project"], ours: true },
  { name: "a text generator of one's own", run: textGenerator, needs: ["add a project"] },
  { name: "the voice settings", run: voiceSettings, needs: ["add a project"] },
  { name: "a provider's update", run: providerUpdate, needs: ["add a project"], ours: true },
  { name: "the limits of a hub", run: hubLimits },
  // Last: it adds accounts and MCP servers that the other steps do not expect.
  { name: "every settings page", run: everySettingsPage, needs: ["add a project"], ours: true },
  { name: "a ChatGPT account that the server keeps", run: keptChatGptAccount, ours: true },
];

/**
 * A guest without an account watches one thread, and the owner sends or dismisses what they write.
 * The guest's page comes to the server directly: no tunnel runs, only one that says it does.
 */
async function guestLink(main) {
  const host = "guests.example.org";
  const other = await main.another("sharing", { prepare: (its, port) => addTunnel(its, host, port) });
  const page = await main.open(undefined, other.origin);
  const walk = { ...main, page, origin: other.origin, token: other.token, sandbox: other.sandbox };
  walk.shoot = (name) => main.shoot(`guest-${name}`, page);
  await signIn(walk);
  await addProject({ ...walk, sandbox: { project: other.sandbox.project } });
  await send(page, "PARITY LOG");
  await said(page, "Read the log.").waitFor();
  await openSettings(walk, "Labs");
  await page.getByRole("button", { name: "I understand" }).click();
  await page.getByRole("switch", { name: "Guest links", exact: true }).click();
  await walk.settle(800);
  await closeSettings(walk);
  const share = async () => {
    await page.keyboard.press("ControlOrMeta+k");
    await page.getByRole("dialog").getByRole("combobox").fill("Share with guest");
    await page.getByRole("option", { name: /^Share with guest/ }).click();
    await page.getByRole("button", { name: "Create link", exact: true }).click();
    const link = page.getByRole("textbox", { name: "Guest link", exact: true });
    await link.waitFor();
    const url = new URL(await link.inputValue());
    assert.equal(url.host, host);
    await walk.shoot("link");
    await page.getByRole("button", { name: "Done", exact: true }).click();
    return `${other.origin}${url.pathname}${url.hash}`;
  };
  const link = await share();

  const guest = await main.open(undefined, other.origin);
  const look = (name) => main.shoot(`guest-there-${name}`, guest);
  // The guest's page has no region of its own for the conversation.
  const sees = (text) => guest.getByText(text).last();
  await guest.goto(link);
  await guest.getByRole("textbox", { name: "Your name", exact: true }).fill("Ada");
  await look("asked");
  await guest.keyboard.press("Enter");
  await sees("Read the log.").waitFor();
  await look("thread");
  // The name is kept: the page comes back without the link's secret and does not ask again.
  assert.equal(new URL(guest.url()).hash, "");
  await guest.reload();
  await sees("Read the log.").waitFor();

  const says = async (text) => {
    await guest.getByRole("textbox", { name: "Message", exact: true }).fill(text);
    await guest.getByRole("button", { name: "Send", exact: true }).click();
  };
  await says("PARITY WRITE a file");
  await page.getByRole("button", { name: "Send message from Ada", exact: true }).waitFor();
  await walk.shoot("waits");
  await page.getByRole("button", { name: "Send message from Ada", exact: true }).click();
  await sees("Wrote parity.txt.").waitFor();
  await says("Now something else");
  await page.getByRole("button", { name: "Dismiss message from Ada", exact: true }).click();
  await walk.settle();
  await look("answered");
  await walk.shoot("answered");

  // The link lets in one browser, and nobody once the owner stops.
  const late = await main.open(undefined, other.origin);
  await late.goto(link);
  await late.getByRole("textbox", { name: "Your name", exact: true }).fill("Eve");
  await late.keyboard.press("Enter");
  await late.getByText("This guest link was already used.", { exact: true }).waitFor();
  await main.shoot("guest-late", late);
  await page.getByRole("button", { name: "Stop sharing", exact: true }).click();
  await guest.getByText("This link has ended", { exact: true }).waitFor();
  await look("ended");
}

/** The steps to take: all, or those whose name has one of the words and what they need. */
export function stepsFor({ real, small, only, imported, upstream }) {
  const all = imported ? IMPORTED : STEPS;
  const possible = all
    .filter((step) => !(upstream && step.ours))
    .filter((step) => imported || (real ? step.real : step.real !== "only"))
    .filter((step) => imported || (small ? step.small : step.small !== "only"));
  if (!only) return possible;
  const wanted = new Set();
  const want = (step) => {
    wanted.add(step);
    for (const name of step.needs ?? []) want(all.find((other) => other.name === name));
  };
  possible.filter((step) => only.some((word) => step.name.includes(word))).forEach(want);
  return possible.filter((step) => wanted.has(step));
}
