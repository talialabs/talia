// Writes expected/inline-scripts.json: the scripts the web app's `embeddedScripts` finds in made-up
// commands (language, text, and where each character stands), and ../../src/inline_scripts/endings.txt,
// the web app's table of file endings. `plain` commands are ones talia leaves in the shell's colours.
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

const filetypes = `${process.env.TALIA_UPSTREAM}/packages/client-runtime/node_modules/@pierre/diffs/dist/utils/getFiletypeFromFileName.js`;

// The module and the two it takes from, in a folder of their own.
const work = mkdtempSync(join(tmpdir(), "inline-scripts-"));
for (const name of ["embeddedScripts.ts", "commandLabel.ts", "syntaxTokens.ts"]) {
  const code = source(name)
    .replace(/from "unbash"/g, `from "${pathToFileURL(need.resolve("unbash"))}"`)
    .replace(
      /from "@pierre\/diffs\/utils\/getFiletypeFromFileName"/,
      `from "${pathToFileURL(filetypes)}"`,
    )
    .replace(/^import .* from "\.\/(?!commandLabel|syntaxTokens).*$/gm, "");
  writeFileSync(join(work, name), code);
}
const { embeddedScripts } = await import(pathToFileURL(join(work, "embeddedScripts.ts")));
const { EXTENSION_TO_FILE_FORMAT } = await import(pathToFileURL(filetypes));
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
  // Double quotes with a `\`, and words put together of parts.
  "bash -c \"echo \\\"hi\\\"\"",
  "bash -c \"echo \\$HOME \\` \\\\ \\n\"",
  "python3 -c \"print(\\\"é\\\")\"",
  "bash -c \"a \\\n b\"",
  "bash -c 'a'\"b\"",
  "bash -c 'say '\\''hi'\\'''",
  "bash -c echo\\ one",
  "bash -c $'ls'",
  "bash -c $\"ls $HOME\"",
  "python3 -c$'print(1)'",
  "bash -c $'a\\nb'",
  "echo $'a\\tb'; bash -c 'ls'",
  "bash -c \"python3 -c \\\"print('x')\\\"\"",
  "bash -c \"bash -c \\\"echo \\\\\\\"deep\\\\\\\"\\\"\"",
  // Here-strings.
  "python3 <<< 'print(1)'",
  "bash <<<\"echo \\\"a\\\"\"",
  "psql -d db <<< \"select 1\"",
  "cat <<< 'x'",
  "python3 3<<< 'x'",
  "python3 tool.py <<< 'data'",
  "ruby <<< 'puts 1' | cat",
  // Lines ending in \r\n.
  "bash <<'EOF'\r\nls\r\nwc\r\nEOF\r\n",
  "python3 -c 'a\r\nb'\r\necho done",
  "bash -c \"a\r\nbash -c 'x'\"",
  // Ruby and Perl.
  "ruby -e 'puts 1'",
  "ruby -ne 'print if /a/' file",
  "ruby -lane 'p $F' -e 'p 2'",
  "ruby -rjson -e 'p JSON'",
  "ruby -W0 -e 'x'",
  "ruby -00 -e 'x'",
  "ruby -W -Ke -e 'x'",
  "ruby -I lib -e 'x'",
  "ruby -eputs file",
  "ruby -ie 'not one'",
  "ruby tool.rb -e 'not one'",
  "ruby <<'EOF'\nputs 1\nEOF",
  "perl -pe 's/a/b/' file",
  "perl -0777ne 'print' x",
  "perl -l0e 'print'",
  "perl -E 'say 1' -e '2'",
  "perl -pie 'not one' x",
  "perl -Me -e 'x'",
  "perl -I lib -e 'x'",
  "perl -e'print 1'",
  "perl script.pl -e 'not one'",
  // SQL shells.
  "psql -c 'select 1'",
  "psql -Atc 'select 1' -c 'select 2' db",
  "psql -h host -U me -d db --command='select 3'",
  "psql -dc 'not one'",
  "psql -f a.sql -c 'select 4'",
  "psql -f - <<EOF\nselect 5\nEOF",
  "psql -f a.sql <<EOF\nselect 6\nEOF",
  "psql db <<EOF\nselect 7\nEOF",
  "psql --file=a.sql <<< 'select 8'",
  "mysql -e 'select 1'",
  "mysql -sNe 'select 1' db",
  "mysql -De 'not one'",
  "mariadb --execute='select 2'",
  "mysql db <<< 'select 3'",
  "sqlite3 a.db 'select 1' 'select 2'",
  "sqlite3 -cmd '.mode csv' a.db 'select 1'",
  "sqlite3 -separator ',' a.db 'select 1'",
  "sqlite3 a.db <<EOF\nselect 1;\nEOF",
  "duckdb -c 'select 1'",
  "duckdb -s 'select 1' a.db",
  "duckdb -f a.sql a.db 'select 2'",
  // Other shells, JavaScript runtimes, AppleScript, PowerShell.
  "fish -c 'echo 1'",
  "fish -lc 'echo 1' --command 'echo 2'",
  "fish -Cc 'not one'",
  "fish --command='echo 3'",
  "fish <<EOF\necho\nEOF",
  "bun -e 'console.log(1)'",
  "bun --print '1+1'",
  "bun --eval=x",
  "bun --inspect -e 'x'",
  "bun run x.ts -e 'not one'",
  "bun <<EOF\nnot piped\nEOF",
  "deno eval 'x()'",
  "deno eval --ext ts 'x()'",
  "deno run a.ts 'not one'",
  "deno --config c eval 'x' 'y'",
  "node --eval='a()'",
  "node -p -e 'x'",
  "node --print",
  "node -e",
  "osascript -e 'tell app \"X\"' -e 'end tell'",
  "osascript -l JavaScript -e 'a()'",
  "osascript -lJavaScript <<EOF\na()\nEOF",
  "osascript -l javascript -e 'x'",
  "osascript a.scpt -e 'not one'",
  "pwsh -NoProfile -Command 'Get-ChildItem'",
  "powershell.exe -nop -c 'ls'",
  "pwsh -ExecutionPolicy Bypass -c 'ls'",
  "pwsh -File a.ps1 -c 'not one'",
  "pwsh -enc abc -c 'not one'",
  "pwsh a.ps1 -c 'not one'",
  "C:\\Python312\\python.exe -c 'x'",
  "\"C:\\Program Files\\Git\\bin\\bash.exe\" -c 'ls'",
  "/usr/bin/env -iu HOME bash -c 'ls'",
  "sudo -nu someone bash -c 'ls'",
  "timeout -vk 5 10 bash -c 'ls'",
  "pypy3 -c 'x'; py -c 'y'; python3x -c 'no'",
  "bash --rcfile x -c 'ls'",
  "bash -c 'ls' --login",
  "bash -s --login",
  "zsh --emulate sh -c 'ls'",
  "zsh -bc 'ls'",
  "ksh -oc 'no'",
  "python3 -Bc 'x'",
  "python3 -cprint",
  "python3 -W -c 'no'",
  // A file written through cat or tee is in the language of its name.
  "cat > a.pl <<EOF\nx\nEOF",
  "cat > a.pm <<EOF\nx\nEOF",
  "cat > a.ps1 <<EOF\nx\nEOF",
  "cat > a.fish <<EOF\nx\nEOF",
  "cat > a.scpt <<EOF\nx\nEOF",
  "cat > src/main.rs <<EOF\nfn main() {}\nEOF",
  "cat > views/a.blade.php <<EOF\nx\nEOF",
  "cat > x.component.ts <<EOF\nx\nEOF",
  "cat > Makefile <<EOF\nx\nEOF",
  "cat > app/Dockerfile <<EOF\nFROM x\nEOF",
  "cat > .env <<EOF\nA=1\nEOF",
  "cat > a.d/plain <<EOF\nx\nEOF",
  "cat &> a.kt <<EOF\nx\nEOF",
  "cat 2> a.py <<EOF\nx\nEOF",
  "tee out.swift >/dev/null <<EOF\nx\nEOF",
  "cat > x.unknown <<EOF\nx\nEOF",
  // Scripts inside substitutions.
  "echo $(date) && bash -c 'ls'",
  "bash -c \"echo `date`\"",
  "python3 -c \"print($(wc -l < a))\"",
  "bash -c \"echo $((1+1))\"",
  "echo $(bash -c 'ls')",
  "x=$(python3 -c 'print(1)'); echo $x",
  "echo \"$(node -e 'a()')\"",
  "echo \"a $(sh -c \"echo \\\"b\\\"\") c\"",
  "diff <(psql -c 'select 1') <(mysql -e 'select 2')",
  "tee >(bash -c 'cat') < a",
  "cat < <(python3 -c 'x')",
  "echo `bash -c 'ls'`",
  "echo \"`node -e 'b()'`\"",
  "echo `bash -c \\'ls\\'`",
  "echo `echo \\`bash -c 'ls'\\``",
  "echo `echo $(bash -c 'ls')`",
  "echo $(echo `bash -c 'ls'`)",
  "echo $(( $(bash -c 'echo 1') + 2 ))",
  "echo $(( 1 + 2 )) && bash -c 'ls'",
  "echo $(( (1) * (2) ))",
  "echo $((bash -c 'ls') | wc)",
  "echo $( (bash -c 'ls') )",
  "echo $(( $(( $(sh -c 'x') )) ))",
  "(( x = $(sh -c 'y') ))",
  "echo ${x:-$(bash -c 'ls')}",
  "echo \"${x:=$(sh -c 'a')}\" ${#y} ${z//\\//-}",
  "echo ${x:-'}'} $(sh -c 'a')",
  "echo ${x:-\"}\"} $(sh -c 'a')",
  "echo ${x:-{a}} && sh -c 'b'",
  "export A=$(bash -c 'ls') B=2",
  "A=$(sh -c 'a') bash -c 'b'",
  "bash -c \"$(cat <<'EOF'\nls -l\nEOF\n)\"",
  "git commit -m \"$(cat <<'EOF'\na ) paren, a \" quote and `ticks`\nEOF\n)\"",
  "x=$(cat <<EOF\n$(sh -c 'a')\nEOF\n)",
  "x=$(python3 <<'PY'\nprint(')')\nPY\n)",
  "cat <<EOF\n$(bash -c 'ls')\nEOF",
  "cat <<EOF\n'$(bash -c 'ls')' \"`sh -c 'x'`\" \\$(sh -c 'no')\nEOF",
  "cat <<'EOF'\n$(bash -c 'no')\nEOF",
  "bash <<EOF\necho $(sh -c 'a')\nEOF",
  "cat > a.py <<EOF\nx = \"$(sh -c 'a')\"\nEOF",
  "cat <<<\"$(sh -c 'a')\"",
  "echo hi > \"$(sh -c 'a').txt\"",
  "$(sh -c 'a') arg",
  "python3 -c \"$(sh -c 'a')\" x",
  "bash -c 'echo $(python3 -c \"print(1)\")'",
  "bash -c 'a=`node -e x`'",
  "bash -c 'bash -c \"echo $(sh -c ls)\"'",
  "sh -c 'sh -c \"sh -c \\\"sh -c \\\\\\\"echo $(sh -c ls)\\\\\\\"\\\"\"'",
  "echo $(echo $(echo $(echo $(echo $(echo $(bash -c 'ls'))))))",
  "echo $(a; bash -c 'b' | python3 -c 'c' && node -e 'd')",
  "echo $(\n  # a ) comment\n  sh -c 'a'\n)",
  "echo $(echo ')' \")\" \\) && sh -c 'a')",
  "echo $(case x in a) sh -c 'a';; (b) sh -c 'b';; *) :;; esac) && sh -c 'c'",
  "echo $(if true; then case $1 in x) sh -c 'a';; esac; fi)",
  "echo $(for x in a b; do sh -c 'a'; done)",
  "echo $(f() { sh -c 'a'; }; f)",
  "echo $(< file) && sh -c 'a'",
  "echo $() `` && sh -c 'a'",
  "echo $(sh -c 'a') `sh -c 'b'` <(sh -c 'c') $(sh -c 'd')",
  "echo a#$(sh -c 'a') # $(sh -c 'no')",
  "echo '$(sh -c no)' \\$(x) && sh -c 'a'",
  "echo \"$\" \"$)\" $ && sh -c 'a'",
  "echo é\"$(python3 -c 'print(\"ü\")')\" `sh -c 'ß'`",
  "echo $(\r\n sh -c 'a\r\nb'\r\n)\r\n",
  "echo $(sh <<'EOF'\nls\nEOF\n)",
  "bash -c \"echo \\$(sh -c 'a')\"",
  "bash -c \"x\\\"$(sh -c 'a')\\\"\"",
  "bash -c pre$(sh -c 'a')post",
  "while read -r x; do sh -c 'a'; done < <(psql -Atc 'select 1')",
  "[[ -n $(sh -c 'a') ]] && echo ${b[$(sh -c 'i')]}",
  "arr=($(sh -c 'a') b)",
  "echo {a,$(sh -c 'a')}",
];
const plain = [
  // Broken: what does not end has no scripts, here or in the web app.
  "echo $(bash -c 'ls'",
  "bash -c 'ls'; echo $(",
  "bash -c 'ls'; echo `",
  "bash -c 'ls'; echo <(",
  "bash -c 'ls'; echo $((1",
  "bash -c 'ls'; echo ${x",
  "bash -c 'ls'; echo \"$(\"",
  "bash -c 'ls'; echo \"$(sh -c 'a')",
  "echo $(sh -c 'a) && sh -c 'b'",
  "echo \"`sh -c 'a'`",
  "bash -c 'ls'; echo $(cat <<EOF\n)",
  "echo $(case x in a) sh -c 'a';; )",
];

// Byte ranges, as the Rust has them.
const bytes = (text, at) => Buffer.byteLength(text.slice(0, at));
const found = (command) =>
  embeddedScripts(command).map((script) => {
    const at = [];
    let index = 0;
    for (const character of script.text) {
      const last = index + character.length - 1;
      at.push([bytes(command, script.starts[index]), bytes(command, script.ends[last])]);
      index += character.length;
    }
    return [script.language, script.text, at];
  });
const cases = same.map((command) => JSON.stringify({ command, scripts: found(command) }));
writeFileSync(
  new URL("expected/inline-scripts.json", import.meta.url),
  `{"same": [\n${cases.join(",\n")}\n],\n"plain": ${JSON.stringify(plain)}}\n`,
);
writeFileSync(
  new URL("../../src/inline_scripts/endings.txt", import.meta.url),
  Object.entries(EXTENSION_TO_FILE_FORMAT)
    .map(([ending, language]) => `${ending} ${language}\n`)
    .join(""),
);
