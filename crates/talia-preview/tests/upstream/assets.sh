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
