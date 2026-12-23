// Writes expected/snapshot_linux.json: the pure rules of SnapShots on Linux, run from the web app's
// own code: how keys are written for the portal and for a compositor's config
// (`linuxCaptureSession.ts`, `captureConfigEdit.ts`), how a config is read and changed
// (`captureConfigKdl.ts`), and what the page says of a desktop (`SnapShotSettings.logic.ts`,
// `SnapShotSetupDialog.logic.ts`). talia's bus names stand where the web app has its own, so that
// the lines are the ones talia writes. Needs `. scripts/upstream-env.sh`, then
// `node snapshot_linux.mjs`.
import { mkdirSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source, withPackages } from "./web.mjs";

const APP_ID = "dev.talialabs.talia.native";
const DESKTOP = "apps/desktop/src/snapShot";
const PAGE = "apps/web/src/components/settings";

const GT = `
const fill = (strings, values) =>
  strings.reduce((out, part, i) => out + part + (i < values.length ? Object.values(values[i])[0] : ""), "");
export const msg = (first, ...values) => {
  if (typeof first === "string") return first;
  if (Array.isArray(first)) return fill(first, values);
  return (strings, ...inner) => fill(strings, inner);
};
export const mSource = (message) => message;
`;

function stub(dir, name, body) {
  mkdirSync(join(dir, "node_modules", name), { recursive: true });
  writeFileSync(join(dir, "node_modules", name, "package.json"), JSON.stringify({ name, type: "module", main: "index.js" }));
  writeFileSync(join(dir, "node_modules", name, "index.js"), body);
}

const chord = (key, ...held) => ({
  key,
  ctrlKey: held.includes("ctrl"),
  modKey: held.includes("mod"),
  altKey: held.includes("alt"),
  shiftKey: held.includes("shift"),
  metaKey: held.includes("meta"),
});

const CHORDS = [
  chord("2", "ctrl", "shift"), chord("s", "mod", "alt"), chord("S", "meta"), chord("f12", "ctrl"),
  chord("f24"), chord("f25", "ctrl"), chord("f0", "ctrl"), chord(" ", "ctrl"), chord("escape", "meta", "shift"),
  chord("esc", "alt"), chord("enter", "ctrl"), chord("tab", "ctrl"), chord("pageup", "ctrl"),
  chord("arrowleft", "ctrl"), chord("down", "ctrl"), chord("+", "ctrl"), chord("-", "ctrl"), chord("\\", "ctrl"),
  chord("`", "ctrl"), chord("~", "ctrl", "shift"), chord('"', "ctrl"), chord("é", "ctrl"), chord("capslock", "ctrl"),
  chord("a", "ctrl", "alt", "shift", "meta"),
];

const KEYS = [
  undefined, "Ctrl+Shift+2", "ctrl+shift+2", "Super+S", "SUPER+super+s", "Ctrl+Alt+F12", "meta+f1", "cmd+9",
  "control+option+k", "Ctrl + Shift + 2", "Shift+2", "2", "mod+2", "Ctrl+space", "Ctrl+Escape", "Ctrl++",
  "Ctrl+", "+Ctrl", "Ctrl+f25", "Ctrl+f01", "Ctrl+a+b", "Ctrl+Alt", "", "Ctrl+a b", "Alt+Shift+Z",
];

const OURS_NIRI = `Ctrl+Shift+2 repeat=false { spawn "gdbus" "call" "--session" "--dest" "${APP_ID}.SnapShot" "--object-path" "/dev/talialabs/talia/SnapShot" "--method" "dev.talialabs.talia.SnapShot.Capture"; }`;
const NIRI = [
  "",
  "\n",
  "input { keyboard { } }\n",
  'binds {\n    Mod+T { spawn "alacritty"; }\n}\n',
  "binds { }\n",
  "binds {}",
  'binds {\n    Mod+T { spawn "alacritty"; }}\n',
  `binds {\n    ${OURS_NIRI}\n}\n`,
  `binds {\n    ${OURS_NIRI.replace("Ctrl+Shift+2", "Super+9")}\n    Mod+Q { close-window; }\n}\n`,
  `binds {\n    ${OURS_NIRI}\n    ${OURS_NIRI.replace("Ctrl+Shift+2", "Alt+F1")}\n}\n`,
  'binds {\n    Ctrl+Shift+2 { spawn "other"; }\n}\n',
  'binds {\n    Shift+Ctrl+2 { spawn "other"; }\n}\n',
  'binds {\n    /-Ctrl+Shift+2 { spawn "other"; }\n}\n',
  `binds {\n    /-${OURS_NIRI}\n}\n`,
  `binds { ${OURS_NIRI}; Mod+Q { close-window; }; }\n`,
  `binds { ${OURS_NIRI} /* keep me */ ; Mod+Q { close-window; }; }\n`,
  `binds {\n    Mod+Q { close-window; } // trailing\n    ${OURS_NIRI} // ours\n}\n`,
  'binds {\r\n    Mod+T { spawn "a"; }\r\n}\r\n',
  'window-rule {\n    match app-id=r#"^a"b$"#\n}\n/* a /* nested */ comment */\nbinds \\\n{\n}\n',
  "binds {\n}\nbinds {\n}\n",
  "binds\n",
  "binds {\n",
  "}\n",
  'binds {\n    Mod+T { spawn "bad \\u{41}"; }\n}\n',
  "node /* open",
  'include "other.kdl"\ninclude optional=true "~/x.kdl"\n',
  'include r"../up.kdl" optional=false\n',
  "include\n",
  'include optional=true\n',
  '(type)node key=(t)"value" 1 2.5 /-skipped=3 /- "gone" { child; }\n',
  "node /-{ hidden; } { shown; }\n",
  "a\u{a0}b\u{3000}c\n",
];

const OURS = `${APP_ID}:capture-window`;
const HYPR = [
  "",
  "bind = SUPER, Q, killactive\n",
  `bind = CTRL SHIFT, 2, global, ${OURS}\n`,
  `  bind=CTRL SHIFT,2,global,${OURS} # mine`,
  `bind = SUPER, 9, global, ${OURS}\nbind = SUPER, Q, killactive\n`,
  `bindd = CTRL SHIFT, 2, Take a picture, global, ${OURS}\n`,
  `bindl = CTRL ALT, P, global, ${OURS}\r\nbind = ALT, X, exec, foo\r\n`,
  "bind = CTRL SHIFT, 2, exec, other\n",
  "bind = SHIFT   CTRL, 2, exec, other\n",
  "bind = $mainMod, 2, workspace, 2\n",
  "# bind = CTRL SHIFT, 2, exec, other\n",
  `bind = , 2, global, ${OURS}\n`,
  "exec-once = waybar",
];
const LUA = [
  "",
  "hl.bind('SUPER + Q', hl.dsp.window.close())\n",
  `hl.bind("CTRL + SHIFT + 2", hl.dsp.global("${OURS}"))\n`,
  `hl.bind('SUPER + 9', hl.dsp.global('${OURS}')); -- mine\n`,
  "hl.bind(\"CTRL + SHIFT + 2\", hl.dsp.exec_cmd('other'))\n",
  "local x = 1\nreturn x\n",
  "local function f()\n  return 1\nend\n",
  "if a then return end\n",
  "-- return\nlocal s = 'return'\n",
  "local s = [[long]]\n",
  "local s = [==[long]==]\n",
  "for i = 1, 2 do\nend\nrepeat until true\n",
];

const EDITS = [];
for (const [format, sources] of [["niri", NIRI], ["hyprland", HYPR], ["hyprland-lua", LUA]]) {
  for (const text of sources) {
    for (const [operation, keys] of [["install", undefined], ["install", "Super+9"], ["remove", undefined]]) {
      EDITS.push({ format, source: text, operation, keys: keys ?? null });
    }
  }
}
EDITS.push({ format: "niri", source: "", operation: "install", keys: "Shift+2" });

const BACKENDS = [null, "screenshot-portal", "gnome-extension", "niri", "kde", "hyprland", "picker"];
const EXTENSIONS = [null, "not-installed", "disabled", "enabled", "restart-required", "error", "unsupported"];
const HELPERS = [null, "not-installed", "update-required", "ready", "error"];
const SHORTCUTS = [
  {}, { shortcutRegistered: true }, { shortcutRegistered: true, shortcutLabel: "Ctrl+Shift+2" },
  { shortcutPending: true }, { shortcutVerified: true }, { shortcutActionRegistered: true },
  { shortcutActionRegistered: false, shortcutMessage: "why" }, { shortcutMessage: "why" },
  { shortcutBinding: "bind" },
];

function states() {
  const list = [];
  const make = (backend, extension, helper, shortcut, more = {}) => ({
    mode: "portal",
    ...(backend ? { linuxBackend: backend } : {}),
    ...(extension ? { gnomeExtension: { status: extension, message: "extension says" } } : {}),
    ...(helper ? { kdeHelper: { status: helper, message: "helper says" }, hyprlandHelper: { status: helper, message: "helper says" } } : {}),
    shortcutRegistered: false,
    shortcutMessage: null,
    message: null,
    ...shortcut,
    ...more,
  });
  let n = 0;
  for (const backend of BACKENDS)
    for (const extension of EXTENSIONS)
      for (const helper of HELPERS) list.push(make(backend, extension, helper, SHORTCUTS[n++ % SHORTCUTS.length]));
  for (const backend of BACKENDS)
    for (const shortcut of SHORTCUTS) list.push(make(backend, backend === "gnome-extension" ? "enabled" : null, "ready", shortcut));
  for (const backend of BACKENDS) list.push(make(backend, "enabled", "ready", {}, { message: "broken" }));
  for (const desktop of ["gnome", "kde", "niri", "hyprland"]) list.push(make("picker", null, null, {}, { linuxDesktop: desktop }));
  list.push({ mode: "unavailable", shortcutRegistered: false, shortcutMessage: null, message: null });
  list.push({ mode: "unavailable", shortcutRegistered: false, shortcutMessage: null, message: "SnapShots require a Wayland session. X11 capture is not supported." });
  return list;
}

const tried = (run) => {
  try {
    return { ok: run() };
  } catch (error) {
    return { error: error.message };
  }
};

await withPackages(async (dir) => {
  symlinkSync(join(process.env.TALIA_UPSTREAM, "apps/desktop/node_modules/effect"), join(dir, "node_modules/effect"));
  stub(dir, "electron", "export const nativeImage = {};");
  stub(dir, "gt-react", GT);
  const put = (name, text) => writeFileSync(join(dir, name), text);
  put("captureConfigEdit.ts", source(`${DESKTOP}/captureConfigEdit.ts`));
  put("captureConfigKdl.ts", source(`${DESKTOP}/captureConfigKdl.ts`));
  const session = source(`${DESKTOP}/linuxCaptureSession.ts`)
    .replace('"/com/t3tools/SnapShot"', '"/dev/talialabs/talia/SnapShot"')
    .replace('"com.t3tools.SnapShot"', '"dev.talialabs.talia.SnapShot"');
  if (!session.includes("dev.talialabs.talia.SnapShot")) throw new Error("the web app's names moved");
  put("linuxCaptureSession.ts", session);
  put("SnapShotSetupDialog.logic.ts", source(`${PAGE}/SnapShotSetupDialog.logic.ts`));
  put(
    "SnapShotSettings.logic.ts",
    source(`${PAGE}/SnapShotSettings.logic.ts`).replace('"./SnapShotSetupDialog.logic"', '"./SnapShotSetupDialog.logic.ts"'),
  );
  const load = (name) => import(pathToFileURL(join(dir, name)).href);
  const edit = await load("captureConfigEdit.ts");
  const kdl = await load("captureConfigKdl.ts");
  const linux = await load("linuxCaptureSession.ts");
  const setup = await load("SnapShotSetupDialog.logic.ts");
  const page = await load("SnapShotSettings.logic.ts");

  const tree = (node) => ({
    name: node.name,
    header: node.header.map((token) => token.value),
    children: node.children.map(tree),
    kept: node.kept ?? null,
  });

  const expected = {
    triggers: CHORDS.map((shortcut) => ({ shortcut, ...tried(() => linux.portalShortcutTrigger(shortcut)) })),
    keys: KEYS.map((input) => ({ input: input ?? null, ...tried(() => edit.captureConfigKeys(input)) })),
    bindings: ["niri", "hyprland", "hyprland-lua"].flatMap((format) =>
      ["Ctrl+Shift+2", "Super+Alt+f5"].map((keys) => ({
        format,
        keys,
        binding: edit.captureConfigBinding(format, APP_ID, keys),
      })),
    ),
    niriBinding: linux.niriCaptureBinding(APP_ID),
    trees: NIRI.map((text) => ({ source: text, ...tried(() => kdl.readKdlNodes(text).map(tree)) })),
    includes: NIRI.map((text) => ({ source: text, ...tried(() => edit.niriConfigIncludes(text)) })),
    conflicts: NIRI.map((text) => ({ source: text, ...tried(() => edit.niriConfigConflict(text, APP_ID, "Ctrl+Shift+2")) })),
    edits: EDITS.map((one) => ({
      ...one,
      ...tried(() => edit.editCaptureConfig(one.source, one.format, APP_ID, one.operation, one.keys ?? undefined)),
    })),
    states: states().map((state) => ({
      state,
      kind: setup.captureSetupBackend(state),
      desktop: setup.captureSetupDesktopName(state) ?? null,
      access: setup.captureSetupAccessReady(state),
      check: setup.captureSetupCheckMessage(state),
      ready: [false, true].map((unsaved) => setup.captureSetupShortcutReady(state, unsaved)),
      steps: ["resume", "access", "shortcut"].map((asked) => setup.captureSetupInitialStep(state, asked)),
      status: [false, true].map((enabled) => page.snapShotStatus(state, enabled)),
      shortcutStatus: page.snapShotShortcutStatus(state),
      button: page.snapShotSetupButtonLabel(state),
      description: page.snapShotDescription(state),
      helper: page.snapShotCaptureHelperStatus(state),
    })),
  };
  const text = JSON.stringify(expected, null, 1).replaceAll("Included with T3 Code.", "Included with talia.");
  writeFileSync(new URL("expected/snapshot_linux.json", import.meta.url), `${text}\n`);
});
