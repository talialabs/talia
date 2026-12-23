// Writes ../../src/shortcuts_defaults.json (the redesigned web app's default bindings, resolved, as the
// server sends rules) and expected/shortcuts.json (which command its own `resolveShortcutCommand`
// chooses for a table of key events and contexts). Needs `. scripts/upstream-env.sh`, then `node keys.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) => execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { maxBuffer: 1 << 28 }).toString("utf8");

const contracts = read("packages/contracts/src/keybindings.ts");
const constant = (name) => contracts.match(new RegExp(`^(export )?const ${name}\\b[\\s\\S]*?;\\n`, "m"))[0].replace(/^export /, "");

const dir = mkdtempSync(join(tmpdir(), "keys-"));
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  const constants = [
    "MAX_WHEN_EXPRESSION_DEPTH",
    "MAX_KEYBINDINGS_COUNT",
    "THREAD_JUMP_KEYBINDING_COMMANDS",
    "MODEL_PICKER_JUMP_KEYBINDING_COMMANDS",
  ];
  writeFileSync(
    join(dir, "contracts.ts"),
    `${constants.map(constant).join("")}const canonicalJsonDigest = () => "";\nexport { ${constants.join(", ")}, canonicalJsonDigest };\n`,
  );
  writeFileSync(
    join(dir, "stubs.ts"),
    "export const isElectron = true;\nexport const isEditableFocused = () => false;\nexport const projectScriptIdFromCommand = () => null;\nexport const getKeyboardLayoutMap = () => undefined;\n",
  );
  const local = (source) =>
    source
      .replaceAll('"@t3tools/contracts"', '"./contracts.ts"')
      .replaceAll('"@t3tools/shared/keybindings"', '"./shared.ts"')
      .replaceAll('"@t3tools/shared/keyboardLayout"', '"./stubs.ts"')
      .replaceAll('"./keybindingMatching.ts"', '"./matching.ts"')
      .replaceAll(/"\.\/env"|"\.\/lib\/editableFocus"|"\.\/projectScripts"/g, '"./stubs.ts"');
  writeFileSync(join(dir, "matching.ts"), local(read("packages/shared/src/keybindingMatching.ts")));
  writeFileSync(join(dir, "shared.ts"), local(read("packages/shared/src/keybindings.ts")));
  writeFileSync(join(dir, "web.ts"), local(read("apps/web/src/keybindings.ts")));
  const shared = await import(join(dir, "shared.ts"));
  const web = await import(join(dir, "web.ts"));
  const defaults = shared.DEFAULT_RESOLVED_KEYBINDINGS;

  // The event a US keyboard sends for a key that is pressed with these modifiers.
  const CODES = {
    "`": "Backquote", "\\": "Backslash", "[": "BracketLeft", "]": "BracketRight", ",": "Comma", "=": "Equal",
    "-": "Minus", ".": "Period", "'": "Quote", ";": "Semicolon", "/": "Slash", "+": "Equal",
  };
  const SHIFTED = { "[": "{", "]": "}", ",": "<", ".": ">", "/": "?", "\\": "|", "=": "+", "-": "_", 1: "!", 2: "@", 3: "#", 4: "$" };
  const NAMED = { escape: "Escape", enter: "Enter", tab: "Tab", home: "Home", end: "End", f6: "F6", arrowup: "ArrowUp", arrowdown: "ArrowDown", arrowleft: "ArrowLeft", arrowright: "ArrowRight" };
  const eventOf = (shortcut, mac) => {
    const meta = shortcut.metaKey || (shortcut.modKey && mac);
    const ctrl = shortcut.ctrlKey || (shortcut.modKey && !mac);
    const name = shortcut.key;
    let key = NAMED[name] ?? name;
    let code = NAMED[name] ?? CODES[name];
    if (/^[a-z]$/.test(name)) {
      code = `Key${name.toUpperCase()}`;
      if (shortcut.shiftKey) key = name.toUpperCase();
    } else if (/^[0-9]$/.test(name)) code = `Digit${name}`;
    if (shortcut.shiftKey) key = SHIFTED[name] ?? key;
    return { key, code: code ?? "", metaKey: meta, ctrlKey: ctrl, shiftKey: shortcut.shiftKey, altKey: shortcut.altKey };
  };

  const events = [];
  const seen = new Set();
  const add = (event) => {
    const id = JSON.stringify(event);
    if (!seen.has(id)) seen.add(id), events.push(event);
  };
  for (const mac of [false, true]) for (const rule of defaults) add(eventOf(rule.shortcut, mac));
  const press = (key, code, mods = "") =>
    add({ key, code, metaKey: mods.includes("m"), ctrlKey: mods.includes("c"), shiftKey: mods.includes("s"), altKey: mods.includes("a") });
  // Without modifiers, with one too many, and keys nothing is bound to.
  for (const [key, code] of [["b", "KeyB"], ["k", "KeyK"], ["1", "Digit1"], ["[", "BracketLeft"], ["c", "KeyC"], ["t", "KeyT"], ["l", "KeyL"], ["g", "KeyG"]]) {
    for (const mods of ["", "c", "m", "cs", "ms", "ca", "ma"]) press(key, code, mods);
  }
  // Other layouts: Russian, AZERTY, Dvorak, and a Mac's Option glyphs.
  for (const mods of ["c", "m", "cs", "ms"]) {
    press("т", "KeyN", mods);
    press("и", "KeyB", mods);
    press(",", "KeyW", mods);
    press(".", "KeyE", mods);
    press("a", "KeyQ", mods);
    press("х", "BracketLeft", mods);
  }
  press("<", "KeyW", "cs");
  press(">", "KeyE", "cs");
  press(".", "Comma", "cs");
  press("∫", "KeyB", "ma");
  press("π", "KeyP", "ma");
  press("˚", "KeyK", "ma");
  press("Dead", "KeyN", "ma");

  const base = { terminalFocus: false, previewFocus: false, editableFocus: false, modelPickerOpen: false, isDesktop: true, isWeb: false };
  const contexts = [
    {},
    { terminalFocus: true },
    { editableFocus: true },
    { editableFocus: true, composerFocus: true },
    { editableFocus: true, composerFocus: true, composerEmpty: true },
    { editableFocus: true, composerFocus: true, turnRunning: true },
    { editableFocus: true, composerFocus: true, draftThreadRoute: true },
    { editableFocus: true, composerFocus: true, composerRequiresModifier: true, turnRunning: true },
    { modelPickerOpen: true },
    { usagePageOpen: true },
  ];

  const custom = (command, key, when) => shared.compileResolvedKeybindingRule({ command, key, ...(when ? { when } : {}) });
  const bindings = [
    [],
    [custom("thread.next", "mod+alt+j"), custom("diff.toggle", "mod+1", "!terminalFocus")],
    [custom("chat.new", "g"), custom("thread.stop", "mod+.", "turnRunning"), custom("sidebar.toggle", "f6", "!editableFocus")],
    [custom("thread.previous", "ctrl+shift+k", "editableFocus && !composerFocus || usagePageOpen"), custom("layout.fill", "mod+shift+[")],
  ];

  const sets = bindings.map((custom) => {
    const rules = shared.mergeWithDefaultKeybindings(custom);
    const answers = [false, true].map((mac) =>
      contexts.map((context) =>
        events.map((event) =>
          web.resolveShortcutCommand(event, rules, {
            platform: mac ? "MacIntel" : "Linux x86_64",
            context: { ...base, isMac: mac, ...context },
          }),
        ),
      ),
    );
    return { custom, answers };
  });

  const here = (path) => new URL(path, import.meta.url);
  writeFileSync(here("../../src/shortcuts_defaults.json"), `[\n${defaults.map((rule) => JSON.stringify(rule)).join(",\n")}\n]\n`);
  mkdirSync(here("expected/"), { recursive: true });
  const line = (value) => JSON.stringify(value);
  writeFileSync(
    here("expected/shortcuts.json"),
    `{"events":[\n${events.map(line).join(",\n")}\n],"contexts":[\n${contexts.map(line).join(",\n")}\n],"sets":[\n${sets
      .map((set) => `{"custom":${line(set.custom)},"answers":[\n${set.answers.map((of) => `[\n${of.map(line).join(",\n")}\n]`).join(",\n")}\n]}`)
      .join(",\n")}\n]}\n`,
  );
  console.log(defaults.length, "defaults,", events.length, "events");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
