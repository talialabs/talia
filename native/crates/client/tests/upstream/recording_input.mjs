// Writes expected/recording_input.json: how the web app's desktop window reads a pressed key
// (`RecordingInput.ts`), and what its page script (`RecordingCursor.ts`) and the drawing over its
// recording (`recordingCompositor.ts`) show at times after a row of events. Needs
// `. scripts/upstream-env.sh`, then `node recording_input.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

// A row of events on a page of 800 by 500, and the times it is looked at. Nothing is looked at
// while the agent's pointer glides, which there is the style sheet's work.
const PAGE = [800, 500];
const key = (t, name, code, held = {}) => ({ t, kind: "key", key: name, code, ...held });
const scenarios = [
  {
    name: "a press is held, dragged and released",
    events: [
      { t: 0, kind: "move", x: 10, y: 20 },
      { t: 100, kind: "down", x: 30, y: 40 },
      { t: 200, kind: "move", x: 130, y: 140 },
      { t: 500, kind: "up", x: 200, y: 150 },
      { t: 1500, kind: "move", x: 300, y: 300 },
    ],
    samples: [50, 150, 250, 499, 500, 800, 1099, 1100, 1600],
  },
  {
    name: "keys and chords",
    events: [
      key(0, "Enter", "Enter"),
      { t: 300, kind: "keyup", key: "Enter", code: "Enter" },
      key(2000, "a", "KeyA", { ctrl: true }),
      { t: 2100, kind: "keyup", key: "a", code: "KeyA" },
      key(4000, "ArrowUp", "ArrowUp", { shift: true }),
      { t: 4100, kind: "keyup", key: "ArrowUp", code: "ArrowUp" },
      key(4200, "Backspace", "Backspace", { ctrl: true, alt: true }),
      { t: 4300, kind: "keyup", key: "Backspace", code: "Backspace" },
      key(6000, "k", "KeyK", { meta: true }),
      { t: 6100, kind: "keyup", key: "k", code: "KeyK" },
    ],
    samples: [10, 290, 1100, 1200, 1201, 2050, 2999, 3000, 4050, 4250, 5300, 6050, 7100],
  },
  {
    name: "what is typed is what a password field shows",
    events: [
      key(0, "Tab", "Tab"),
      { t: 50, kind: "keyup", key: "Tab", code: "Tab" },
      key(100, "s", "KeyS", { secret: true }),
      { t: 150, kind: "keyup", key: "s", code: "KeyS" },
      key(200, "E", "KeyE", { shift: true, secret: true }),
      { t: 250, kind: "keyup", key: "E", code: "KeyE" },
      key(300, "7", "Digit7", { secret: true }),
      { t: 350, kind: "keyup", key: "7", code: "Digit7" },
      key(400, " ", "Space", { secret: true }),
      { t: 450, kind: "keyup", key: " ", code: "Space" },
      // AltGr on Windows.
      key(500, "@", "", { ctrl: true, alt: true, secret: true }),
      { t: 550, kind: "keyup", key: "@", code: "" },
      key(600, "å", "", { alt: true, secret: true }),
      { t: 650, kind: "keyup", key: "å", code: "" },
    ],
    samples: [25, 120, 220, 320, 420, 520, 620, 700],
  },
  {
    name: "the agent moves and presses",
    events: [
      { t: 0, kind: "move", x: 40, y: 50 },
      { t: 100, kind: "controller", controller: "agent" },
      { t: 200, kind: "agent", x: 100, y: 100 },
      { t: 1200, kind: "agent", x: 400, y: 250, click: true },
      { t: 1300, kind: "move", x: 41, y: 51 },
      { t: 3000, kind: "controller", controller: "human" },
      { t: 3500, kind: "controller", controller: "none" },
    ],
    samples: [50, 150, 400, 899, 1100, 1400, 1500, 1800, 1801, 2500, 3200, 3700],
  },
  {
    name: "the pointer leaves",
    events: [
      { t: 0, kind: "down", x: 40, y: 50 },
      key(10, "Escape", "Escape"),
      { t: 20, kind: "agent", x: 10, y: 10 },
      { t: 200, kind: "leave" },
      { t: 400, kind: "move", x: 60, y: 70 },
    ],
    samples: [100, 300, 500],
  },
  ...[
    [false, false],
    [true, false],
    [false, true],
  ].map(([keys, mouse]) => ({
    name: `keys ${keys}, mouse ${mouse}`,
    options: { showKeyPresses: keys, showMousePresses: mouse },
    events: [
      { t: 0, kind: "down", x: 40, y: 50 },
      key(10, "Enter", "Enter"),
      { t: 20, kind: "agent", x: 10, y: 10, click: true },
      { t: 30, kind: "keyup", key: "Enter", code: "Enter" },
      { t: 40, kind: "up", x: 40, y: 50 },
    ],
    samples: [200, 500],
  })),
];

const labelled = [];
for (const name of [
  "a", "Z", "7", "/", " ", "Space", "Enter", "Tab", "Backspace", "Delete", "Escape", "ArrowUp",
  "ArrowDown", "ArrowLeft", "ArrowRight", "Home", "End", "PageUp", "PageDown", "F5", "Control",
  "Alt", "Shift", "Meta", "Dead", "Process", "Unidentified", "", "é", "ß",
]) {
  for (let mods = 0; mods < 16; mods++) {
    labelled.push({
      key: name,
      alt: !!(mods & 1),
      ctrl: !!(mods & 2),
      meta: !!(mods & 4),
      shift: !!(mods & 8),
    });
  }
}

const element = () => ({
  style: { setProperty() {} },
  isConnected: false,
  setAttribute() {},
  appendChild() {},
  remove() {},
});

const dir = mkdtempSync(join(tmpdir(), "recording-input-"));
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  writeFileSync(join(dir, "RecordingInput.ts"), read("apps/desktop/src/preview/RecordingInput.ts"));
  writeFileSync(join(dir, "SvgIcon.ts"), read("apps/desktop/src/preview/SvgIcon.ts"));
  writeFileSync(join(dir, "RecordingCursor.ts"), read("apps/desktop/src/preview/RecordingCursor.ts"));
  const compositor = read("apps/web/src/browser/recordingCompositor.ts").replace(
    'import { readPreviewAnnotationTheme } from "./annotationTheme";',
    'const readPreviewAnnotationTheme = () => ({ primary: "" });',
  );
  // Node takes types out of a file, but not a field that a constructor's parameter declares.
  const plain = compositor.replace(
    /constructor\(\s*private readonly options: (\w+),\s*private readonly primaryColor: string,\s*\) \{\}/,
    "options; primaryColor; constructor(options, primaryColor) { this.options = options; this.primaryColor = primaryColor; }",
  );
  writeFileSync(join(dir, "compositor.ts"), `${plain}\nexport { RecordingDecorations };\n`);
  const input = await import(join(dir, "RecordingInput.ts"));
  const guest = await import(join(dir, "RecordingCursor.ts"));
  const { RecordingDecorations } = await import(join(dir, "compositor.ts"));

  const labels = labelled.map((one) => {
    const pressed = { key: one.key, altKey: one.alt, ctrlKey: one.ctrl, metaKey: one.meta, shiftKey: one.shift };
    return { ...one, mac: input.recordingKeyLabel(pressed, true), other: input.recordingKeyLabel(pressed, false) };
  });

  const looked = scenarios.map((scenario) => {
    const options = scenario.options ?? { showKeyPresses: true, showMousePresses: true };
    let now = 0;
    const timers = new Map();
    let ids = 0;
    const frames = [];
    const heard = new Map();
    const made = [];
    globalThis.MutationObserver = class {
      observe() {}
      disconnect() {}
    };
    const document = {
      activeElement: null,
      createElement() {
        const one = element();
        made.push(one);
        return one;
      },
      createElementNS: () => element(),
      documentElement: { append() {} },
      addEventListener() {},
      removeEventListener() {},
    };
    const window = {
      innerWidth: PAGE[0],
      innerHeight: PAGE[1],
      navigator: { platform: "Linux" },
      addEventListener: (type, listener) => heard.set(type, listener),
      removeEventListener() {},
      requestAnimationFrame: (run) => frames.push(run),
      cancelAnimationFrame() {},
      setTimeout: (run, wait) => (timers.set(++ids, { at: now + wait, run }), ids),
      clearTimeout: (id) => timers.delete(id),
    };
    const decorations = new RecordingDecorations(
      { ...options, frameRate: 30 },
      "",
    );
    const cursors = guest.installRecordingCursor(document, window, options, (one) =>
      decorations.apply(one, now),
    );
    // In the order they are made: the style sheet, this person's pointer, the agent's.
    const [, human, agent] = made;
    const passTo = (time) => {
      for (const [id, timer] of [...timers]) {
        if (timer.at <= time) {
          timers.delete(id);
          now = timer.at;
          timer.run();
        }
      }
      now = time;
    };
    const happen = (event) => {
      const at = { pointerType: "mouse", clientX: event.x, clientY: event.y };
      if (event.kind === "move") heard.get("pointermove")(at);
      if (event.kind === "down") heard.get("pointerdown")(at);
      if (event.kind === "up") heard.get("pointerup")(at);
      if (event.kind === "leave") heard.get("pointerout")({ relatedTarget: null });
      if (event.kind === "agent") cursors.move({ x: event.x, y: event.y }, event.click ? "click" : "move");
      if (event.kind === "controller") cursors.setController(event.controller);
      if (event.kind === "key" || event.kind === "keyup") {
        document.activeElement = event.secret
          ? { tagName: "INPUT", getAttribute: () => "password" }
          : { tagName: "BODY", getAttribute: () => null };
        heard.get(event.kind === "key" ? "keydown" : "keyup")({
          key: event.key,
          code: event.code,
          metaKey: !!event.meta,
          ctrlKey: !!event.ctrl,
          altKey: !!event.alt,
          shiftKey: !!event.shift,
          isComposing: false,
          repeat: false,
        });
      }
      for (const run of frames.splice(0)) run();
    };
    const place = (one) => one.style.transform.match(/translate\((.*)px, (.*)px\)/).slice(1).map((n) => Number(n) * 2);
    const look = () => {
      const seen = { cursor: null, agent: null, ring: null, badge: null };
      if (human.style.display === "block") seen.cursor = place(human);
      if (agent.style.display === "block") seen.agent = [...place(agent), Number(agent.style.opacity)];
      let font = 0;
      let alpha = 1;
      let path = null;
      const context = {
        save() {},
        restore: () => (alpha = 1),
        beginPath() {},
        set lineWidth(value) {
          path = { line: value };
        },
        set globalAlpha(value) {
          alpha = value;
        },
        set font(value) {
          font = value;
        },
        ellipse: (x, y, rx, ry) => (seen.ring = [x, y, rx, ry, path.line]),
        roundRect: (x, y, w, h, r) => (seen.badge = [x, y, w, h, r]),
        fill() {
          if (seen.ring && seen.ring.length === 5) seen.ring.push(alpha);
        },
        stroke: () => seen.ring.push(alpha),
        // Ten pixels a unit, whatever the font.
        measureText: (words) => ({ width: words.length * 10 }),
        fillText: (words) => seen.badge.push(words),
      };
      decorations.draw(context, PAGE[0] * 2, PAGE[1] * 2, now);
      return seen;
    };
    const events = [...scenario.events];
    const seen = scenario.samples.map((time) => {
      while (events.length && events[0].t <= time) {
        const event = events.shift();
        passTo(event.t);
        happen(event);
      }
      passTo(time);
      return { t: time, ...look() };
    });
    return { name: scenario.name, options, events: scenario.events, seen };
  });

  writeFileSync(
    new URL("./expected/recording_input.json", import.meta.url),
    `${JSON.stringify({ page: PAGE, labels, scenarios: looked })}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}
