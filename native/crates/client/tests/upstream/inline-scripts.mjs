// Writes expected/inline-scripts.json: where the web app's `embeddedScripts` finds the scripts of
// made-up commands. `plain` commands are ones talia leaves in the shell's colours.
// Needs `. scripts/upstream-env.sh`, then `node inline-scripts.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const folder = "packages/client-runtime/src/work-log";
const source = (name) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${folder}/${name}`], {
    encoding: "utf8",
  });
const need = createRequire(`${process.env.TALIA_UPSTREAM}/packages/client-runtime/package.json`);

// The module and the two it takes from, in a folder of their own.
const work = mkdtempSync(join(tmpdir(), "inline-scripts-"));
for (const name of ["embeddedScripts.ts", "commandLabel.ts", "syntaxTokens.ts"]) {
  const code = source(name)
    .replace(/from "unbash"/g, `from "${pathToFileURL(need.resolve("unbash"))}"`)
    .replace(
      /from "@pierre\/diffs\/utils\/getFiletypeFromFileName"/,
      `from "${pathToFileURL(`${process.env.TALIA_UPSTREAM}/packages/client-runtime/node_modules/@pierre/diffs/dist/utils/getFiletypeFromFileName.js`)}"`,
    )
    .replace(/^import .* from "\.\/(?!commandLabel|syntaxTokens).*$/gm, "");
  writeFileSync(join(work, name), code);
}
const { embeddedScripts } = await import(pathToFileURL(join(work, "embeddedScripts.ts")));
rmSync(work, { recursive: true });

const same = [
  "bash -c 'echo \"$HOME\" | wc -l'",
  "bash -lc \"grep -n $1 file.rs\"",
  "/usr/bin/sh -e -c 'set -x; ls' name arg",
  "bash -o pipefail -c 'a | b'",
  "bash -oe pipefail -c 'a | b'",
  "bash -c -x 'ls'",
  "bash -c -- '-n'",
  "zsh +c 'ls'",
  "zsh -oshwordsplit -c 'ls'",
  "bash script.sh -c 'not one'",
  "bash --norc -c 'ls'",
  "bash -c 'ls' --norc",
  "FOO=1 env -u BAR BAZ=2 bash -c 'ls'",
  "timeout -k 5 30 bash -c 'sleep 1'",
  "sudo -u someone nice -n 5 sh -c 'id'",
  "cd /tmp && python3 -c 'print(1)' > out.txt 2>&1",
  "python -uc 'import sys'",
  "python3.12 -W ignore -c 'x = 1'; node -e 'a()' | cat",
  "python -m pytest -c 'not one'",
  "python tool.py -c 'not one'",
  "node --require ./a.js -p '1 + 1'",
  "node -pe 'process.pid'",
  "node app.js -e 'not one'",
  "if true; then bash -c 'ls'; fi",
  "(bash -c 'ls')\nbash -c \"echo two\"",
  "bash -c 'python3 -c \"print(2)\"'",
  "echo 'bash -c x' # bash -c 'no'",
  "echo bash -c 'ls'",
  "bash -c ''",
  "bash -c ls",
  "bash -c 'open",
  "echo é && bash -c 'echo ü'",
  "bash <<'EOF'\nls\nEOF",
  "python3 <<EOF\nprint(1)\nEOF\necho done",
  "node - <<'X'\na()\nX",
  "bash -s -- arg <<'EOF'\nls\nEOF",
  "sh -e <<-EOF\n\tls\n\tEOF",
  "cat <<'SQL' | psql\nselect 1\nSQL",
  "wc -l <<JSON\n{}\nJSON",
  "cat > tool.py <<EOF\nx = 1\nEOF",
  "cat <<'EOF' >> a/b.sh\nls\nEOF",
  "tee -a notes.md <<EOF\n# x\nEOF",
  "cat > plain <<EOF\nx\nEOF",
  "python3 tool.py <<EOF\ndata\nEOF",
  "python3 -c 'x' <<py\ny = 1\npy",
  "cat <<A <<B\none\nA\ntwo\nB",
  "python3 3<<EOF\nx\nEOF",
  "bash <<'EOF'\npython3 <<'PY'\nx\nPY\nEOF",
  "bash <<EOF\nEOF",
];
const plain = [
  "bash -c \"echo \\\"hi\\\"\"",
  "bash -c 'a'\"b\"",
  "echo $(date) && bash -c 'ls'",
  "python3 -c$'print(1)'",
];

// Byte ranges, as the Rust has them.
const bytes = (text, at) => Buffer.byteLength(text.slice(0, at));
const found = (command) =>
  embeddedScripts(command).map((script) => [
    bytes(command, script.starts[0]),
    bytes(command, script.ends.at(-1)),
    script.language,
  ]);
const expected = {
  same: same.map((command) => ({ command, scripts: found(command) })),
  plain,
};
writeFileSync(new URL("expected/inline-scripts.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
