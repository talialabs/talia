#!/usr/bin/env bash
# Copies the scripts upstream runs in pages into data/: its own, and from its
# playwright-core the engine it reads and addresses pages with, with that one's
# licence.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
core=$(cd "$TALIA_UPSTREAM/apps/server" && node -e 'console.log(require("path").dirname(require.resolve("playwright-core/package.json")))')
out="$here/../../data/playwright"
mkdir -p "$out"
node - "$core" "$out/injected.js" <<'JS'
const fs = require("fs");
const [core, out] = process.argv.slice(2);
const bundle = fs.readFileSync(`${core}/lib/coreBundle.js`, "utf8");
const at = bundle.indexOf('"packages/playwright-core/src/generated/injectedScriptSource.ts"()');
if (at < 0) throw new Error("the engine is not where it was");
const literal = /= ('(?:\\.|[^'\\])*');/s.exec(bundle.slice(at))[1];
fs.writeFileSync(out, new Function(`return ${literal}`)());
JS
cp "$core/LICENSE" "$core/NOTICE" "$out/"
node -p "require('$core/package.json').version" > "$out/VERSION"

preview="$TALIA_UPSTREAM/apps/server/src/preview"
cp "$preview/snapshot.raw.js" "$here/../../data/page_state.js"
cp "$preview/maskedText.raw.js" "$here/../../data/masked_text.js"
cp "$preview/shrinkImage.raw.js" "$here/../../data/shrink_image.js"
cp "$preview/recordingEncoder.raw.js" "$here/../../data/recording_encoder.js"

# Upstream's own helpers for typing, without their types, and Playwright's table
# of keys, as its keyboard reads it.
node - "$TALIA_UPSTREAM" "$core" "$here/../../data" <<'JS'
const fs = require("fs");
const { stripTypeScriptTypes } = require("module");
const [upstream, core, data] = process.argv.slice(2);
const slice = (text, from, to) => {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`not found: ${from} .. ${to}`);
  return text.slice(start, end);
};
const page = fs.readFileSync(`${upstream}/apps/server/src/preview/ServerBrowserPage.ts`, "utf8");
const helper = (from, to, call) =>
  `${stripTypeScriptTypes(slice(page, from, to)).replace(/[ \t]+$/gm, "").trim()}\n${call}\n`;
fs.writeFileSync(`${data}/text_target.js`, `function(fill) {\n${helper("const textTarget = ", "type FrameFocus", "return textTarget(this === globalThis ? null : this, fill);")}}\n`);
fs.writeFileSync(`${data}/guard_typing.js`, `function(timeout) {\n${helper("const guardTyping = ", "export const type = ", "return guardTyping(this, timeout);")}}\n`);

const bundle = fs.readFileSync(`${core}/lib/coreBundle.js`, "utf8");
const table = slice(bundle, "keypadLocation = 3;", "\n  }\n});");
const build = slice(bundle, "function buildLayoutClosure(", "\nvar keypadLocation2");
const aliases = slice(bundle, "aliases = /* @__PURE__ */ new Map([", "usKeyboardLayout = buildLayoutClosure");
const layout = new Function(
  `const assert = (ok) => { if (!ok) throw new Error("assert"); }; let keypadLocation, USKeyboardLayout, aliases;\n${table}\n${aliases}\n${build}\nreturn Object.fromEntries(buildLayoutClosure(USKeyboardLayout));`,
)();
fs.writeFileSync(`${data}/keyboard_layout.json`, `${JSON.stringify(layout)}\n`);
JS
