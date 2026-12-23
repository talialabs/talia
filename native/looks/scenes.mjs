// What is compared. `web` does on the page, and `app` on the native app, what opens more of a scene.
export const THEMES = ["light", "dark"];

const pause = (page) => page.waitForTimeout(800);

// An opened thread stands where each side left it. Both are scrolled until the anchor line is
// centred at this height, or every line would count as moved.
const ANCHOR = "Worked for";
const ANCHOR_Y = 80;

/** Scrolls the list the anchor is in. */
const align = (page) =>
  page.getByText(ANCHOR).first().evaluate((line, y) => {
    let list = line.parentElement;
    while (list && !(list.scrollHeight > list.clientHeight && /auto|scroll/.test(getComputedStyle(list).overflowY))) list = list.parentElement;
    const box = line.getBoundingClientRect();
    list.scrollTop += box.top + box.height / 2 - y;
  }, ANCHOR_Y);

/** The centre of the line of a tool call that says `words`, in the native app's tree. */
function lineOf(tree, words) {
  const said = tree.elements.find((e) => e.text?.includes(words) && e.path.includes("/work/"));
  if (!said) throw new Error(`no tool call says ${words}`);
  const line = tree.elements.find((e) => e.path === said.path.slice(0, said.path.indexOf("/work/") + 5));
  const [x, y, w, h] = line.rect;
  return { x: x + Math.min(40, w / 2), y: y + h / 2 };
}

export const SCENES = [
  { name: "thread", thread: "fog", expect: "All 14 tests", what: "A finished thread: markdown, code, a table, the work folded away" },
  {
    name: "tools",
    thread: "fog",
    expect: "All 14 tests",
    what: "The same with the work open and a failed command in it",
    web: async (page) => {
      await page.getByText("Worked for").click();
      await pause(page);
      // The web app gathers calls; the one that failed is inside.
      await page.getByRole("button", { name: /^Changed 1 file/ }).click();
      await pause(page);
      await page.getByRole("button", { name: /Run the signal tests/ }).click();
      await pause(page);
      await align(page);
      await pause(page);
    },
    app: async (draw) => {
      const fold = { t: 0.3, type: "tap", key: "fold", wait_s: 15 };
      const first = await draw([fold]);
      const group = { t: 1.2, type: "tap", ...lineOf(first.tree, "Changed 1 file") };
      const gathered = await draw([fold, group]);
      const call = { t: 1.5, type: "tap", ...lineOf(gathered.tree, "Run the signal tests") };
      const opened = await draw([fold, group, call]);
      const anchor = opened.tree.elements.find((e) => e.text?.startsWith(ANCHOR));
      const dy = ANCHOR_Y - (anchor.rect[1] + anchor.rect[3] / 2);
      const wheel = { t: 1.8, type: "wheel", x: 700, y: 400, dy };
      return draw([fold, group, call, wheel, { t: 2.2, type: "pointer-leave" }]);
    },
  },
  {
    name: "palette",
    thread: "fog",
    expect: "All 14 tests",
    what: "The command palette as it opens",
    web: async (page) => {
      await page.keyboard.press("Control+k");
      await pause(page);
    },
    app: (draw) => draw([{ t: 0.5, type: "key", name: "k", cmd: true }]),
  },
  {
    name: "palette-search",
    thread: "fog",
    expect: "All 14 tests",
    what: "The command palette searched",
    web: async (page) => {
      await page.keyboard.press("Control+k");
      await pause(page);
      await page.keyboard.type("tide");
      await pause(page);
    },
    app: (draw) =>
      draw([
        { t: 0.5, type: "key", name: "k", cmd: true },
        { t: 1, type: "type", text: "tide" },
      ]),
  },
  { name: "approval", thread: "tides", expect: "May I remove them?", what: "A command that waits for approval" },
  { name: "working", thread: "buoys", expect: "I'll read the new chart", what: "A turn that is at work" },
  { name: "failed", thread: "tide-log", expect: "read the log first", what: "A turn that failed, with its error" },
];
