// Writes expected/keys_page.json: what the redesigned web app's Keybindings settings make of a table
// of bindings, searches, conditions and key presses (`KeybindingsSettings.logic.ts`), with its
// the names and the parts of the commands from the pinned one. Needs `. scripts/upstream-env.sh`,
// then `node keys_page.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const read = (path) => execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { maxBuffer: 1 << 28 }).toString("utf8");
const LOGIC = "apps/web/src/components/settings/KeybindingsSettings.logic.ts";
// The names ("Composer: Effort") and the parts of the page are the pinned web app's.
const pinned = readFileSync(join(upstream, LOGIC), "utf8");
const span = (source, from, to) => source.slice(source.indexOf(from), source.indexOf(to));
const NAMES = ["const COMMAND_LABELS", "function titleCaseCommandSegment"];
const parts = span(pinned, "export interface KeybindingGroup", "export function buildKeybindingRows");

const contracts = read("packages/contracts/src/keybindings.ts");
const constant = (name) => contracts.match(new RegExp(`^(export )?const ${name}\\b[\\s\\S]*?;\\n`, "m"))[0].replace(/^export /, "");

const dir = mkdtempSync(join(tmpdir(), "keys-page-"));
try {
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  const constants = [
    "MAX_WHEN_EXPRESSION_DEPTH",
    "MAX_KEYBINDINGS_COUNT",
    "THREAD_JUMP_KEYBINDING_COMMANDS",
    "MODEL_PICKER_JUMP_KEYBINDING_COMMANDS",
    "THREAD_KEYBINDING_COMMANDS",
    "MODEL_PICKER_KEYBINDING_COMMANDS",
    "LAYOUT_KEYBINDING_COMMANDS",
    "STATIC_KEYBINDING_COMMANDS",
  ];
  writeFileSync(
    join(dir, "contracts.ts"),
    `${constants.map(constant).join("")}const canonicalJsonDigest = () => "";\nexport { ${constants.join(", ")}, canonicalJsonDigest };\n`,
  );
  writeFileSync(
    join(dir, "stubs.ts"),
    [
      "export const isElectron = true;",
      "export const isEditableFocused = () => false;",
      "export const projectScriptIdFromCommand = () => null;",
      "export const getKeyboardLayoutMap = () => undefined;",
      'export const isMacPlatform = (platform) => /mac|iphone|ipad|ipod/i.test(platform);',
      "export const msg = (first, ...rest) => {",
      "  if (Array.isArray(first)) return first.raw ? String.raw(first, ...rest.map((v) => Object.values(v)[0])) : first;",
      '  if (typeof first === "object") return (strings, ...values) => msg(strings, ...values);',
      "  return first;",
      "};",
      "export const mSource = (message, ...values) =>",
      "  Array.isArray(message) ? msg(message, ...values) : message;",
    ].join("\n"),
  );
  const local = (source) =>
    source
      .replaceAll('"@t3tools/contracts"', '"./contracts.ts"')
      .replaceAll('"@t3tools/shared/keybindings"', '"./shared.ts"')
      .replaceAll('"@t3tools/shared/keyboardLayout"', '"./stubs.ts"')
      .replaceAll('"@t3tools/shared/path"', '"./path.ts"')
      .replaceAll('"./keybindingMatching.ts"', '"./matching.ts"')
      .replaceAll(/"\.\/env"|"\.\/lib\/editableFocus"|"\.\/projectScripts"|"gt-react"|"\.\.\/\.\.\/lib\/utils"/g, '"./stubs.ts"')
      .replaceAll('"../../keybindings"', '"./web.ts"')
      .replaceAll('"../usage/usageShortcuts"', '"./usage.ts"')
      .replace(/import type [^;]*;\n/g, "");
  writeFileSync(join(dir, "matching.ts"), local(read("packages/shared/src/keybindingMatching.ts")));
  writeFileSync(join(dir, "shared.ts"), local(read("packages/shared/src/keybindings.ts")));
  writeFileSync(join(dir, "web.ts"), local(read("apps/web/src/keybindings.ts")));
  // Only the folding of search text is taken from the paths module.
  const path = read("packages/shared/src/path.ts");
  const folding = path.slice(path.indexOf("const LATIN_FOLDS"), path.indexOf("export function newProjectFolderName"));
  writeFileSync(join(dir, "path.ts"), folding);
  const usage = read("apps/web/src/components/usage/usageShortcuts.ts").replace(/export function resolveUsageShortcut[\s\S]*$/, "");
  writeFileSync(join(dir, "usage.ts"), local(usage).replace(/ as const satisfies [\s\S]*?\[\];/g, ";"));
  writeFileSync(join(dir, "logic.ts"), local(read(LOGIC)).replace(span(read(LOGIC), ...NAMES), () => span(pinned, ...NAMES)) + parts);
  const layout = read("apps/web/src/layout/layoutBehavior.ts");
  const scrolling = [...layout.match(/SCROLLING_WORKSPACE_COMMANDS[\s\S]*?\]\)/)[0].matchAll(/"([a-zA-Z.]+)"/g)].map((match) => match[1]);

  const shared = await import(join(dir, "shared.ts"));
  const logic = await import(join(dir, "logic.ts"));
  const statics = (await import(join(dir, "contracts.ts"))).STATIC_KEYBINDING_COMMANDS;

  const custom = (command, key, when) => shared.compileResolvedKeybindingRule({ command, key, ...(when ? { when } : {}) });
  const sets = [
    [],
    [custom("thread.next", "mod+alt+j"), custom("diff.toggle", "mod+1", "!terminalFocus"), custom("chat.new", "mod+k")],
    [custom("sidebar.toggle", "mod+b", "false"), custom("theme.select", "f6", "true"), custom("script.build.run", "mod+shift+b")],
    [custom("chat.new", "mod+n", "!terminalFocus && foo || bar"), custom("thread.pin", "ctrl+shift+,", "!(a && b)"), custom("navigation.back", "mod++")],
  ];
  const queries = ["", "new thread", "cmd+k", "⌘⇧", "ctrl k", "+", "cmd++", "unassigned", "always", "custom", "default", "terminalFocus", "mod+shift", "project", "esc", "zzz"];
  const tables = [];
  for (const [index, of] of sets.entries()) {
    const merged = shared.mergeWithDefaultKeybindings(of);
    for (const platform of ["MacIntel", "Linux x86_64"]) {
      for (const send of index === 1 ? ["enter", "mod-enter", "mod-enter-multiline"] : ["enter"]) {
        const rows = logic.buildKeybindingRows(merged, platform, send);
        tables.push({
          custom: of,
          platform,
          send,
          rows: rows.map((row) => [row.command, row.key, row.when, row.source, row.isUnassigned, row.defaultKey, row.defaultWhen, row.conflicts, row.previewLabels]),
          found: queries.map((query) => [query, logic.filterKeybindingRows(rows, query, undefined, platform).map((row) => rows.indexOf(row))]),
        });
      }
    }
  }
  const names = [...new Set([...statics, "script.open-pr.run", "thread.jump.3", "modelPicker.jump.2", "some.new_thing-here"])];
  const labels = names.map((command) => [command, logic.commandLabel(command)]);
  const grouped = logic.groupKeybindingRows(names.map((command) => ({ command })));
  const groups = grouped.map((group) => [group.title, group.rows.map((row) => row.command)]);
  const options = logic.buildKeybindingCommandOptions(shared.mergeWithDefaultKeybindings(sets[2]));
  const whens = ["", "a", "!a", "a && b || c", "a && (b || c)", "!(a && !b)", "true", "false", "a &&", "(a", "a b", "a | b", "a&&b", "!!a", "  terminalFocus  ", "1a", "a.b", "a-b"];
  const parsed = whens.map((text) => {
    const answer = logic.parseWhenExpressionDraft(text);
    return [text, answer.ok, answer.ok ? logic.whenAstToExpression(answer.value) : answer.message];
  });
  const typed = ["mod+k", "cmd+shift+[", "ctrl+alt+j", "meta+f6", "mod++", "mod+space", "esc", "mod+shift+esc", "shift", "mod+k+j", "a+b", "", "+", "mod+alt+arrowup"].map((text) => {
    const shortcut = shared.parseKeybindingShortcut(text);
    return [text, shortcut ? logic.shortcutToKeybindingInput(shortcut) : null];
  });
  const events = JSON.parse(readFileSync(new URL("expected/shortcuts.json", import.meta.url))).events;
  const recorded = events.map((event) =>
    ["MacIntel", "Linux x86_64"].map((platform) => logic.keybindingFromKeyboardEvent(event, platform, { layoutCharacter: true })),
  );
  const variables = logic.buildWhenVariableOptions();

  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  const line = (value) => JSON.stringify(value);
  const lines = (values) => `[\n${values.map(line).join(",\n")}\n]`;
  writeFileSync(
    new URL("expected/keys_page.json", import.meta.url),
    `{"commands":${line(statics)},\n"scrolling":${line(scrolling)},\n"labels":${lines(labels)},\n"groups":${lines(groups)},\n"options":${line(options)},\n"whens":${lines(parsed)},\n"typed":${lines(typed)},\n"variables":${line(variables)},\n"recorded":${lines(recorded)},\n"tables":[\n${tables
      .map((table) => `{"custom":${line(table.custom)},"platform":${line(table.platform)},"send":${line(table.send)},"rows":${lines(table.rows)},"found":${lines(table.found)}}`)
      .join(",\n")}\n]}\n`,
  );
  console.log(tables.length, "tables,", events.length, "events");
} finally {
  rmSync(dir, { recursive: true, force: true });
}
