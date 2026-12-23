// What upstream's own generators print for a tree of commands, into
// tests/fixtures/completions, and the parts of their scripts that no command
// changes, into src/completions.
//
//   . scripts/upstream-env.sh && node crates/talia-cli/tests/oracle/completions.mjs

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const { generate } = await import(
  pathToFileURL(join(upstream, "apps/server/node_modules/effect/dist/cli/Completions.js"))
);

const here = dirname(fileURLToPath(import.meta.url));
const fixtures = join(here, "../fixtures/completions");
const src = join(here, "../../src/completions");
const tree = JSON.parse(readFileSync(join(fixtures, "tree.json"), "utf8"));
const descriptor = (command) => ({
  ...command,
  description: command.description ?? undefined,
  flags: command.flags.map((flag) => ({ ...flag, description: flag.description ?? undefined })),
  arguments: command.arguments.map((a) => ({ ...a, description: a.description ?? undefined })),
  subcommands: command.subcommands.map(descriptor),
});

for (const shell of ["bash", "zsh", "fish", "powershell"]) {
  const script = generate("talia", shell, descriptor(tree));
  writeFileSync(join(fixtures, `${shell}.txt`), script);
}

const between = (text, from, to) => {
  const start = text.indexOf(from);
  const end = text.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`upstream's script has changed: ${from}`);
  return text.slice(start, end);
};
const nothing = { name: "talia", flags: [], arguments: [], subcommands: [] };
const bash = generate("talia", "bash", nothing);
writeFileSync(join(src, "helpers.bash"), between(bash, "if ! type _init_completion", "_talia()\n"));
const powershell = generate("talia", "powershell", nothing);
const opening = "Register-ArgumentCompleter -Native -CommandName 'talia' -ScriptBlock {\n";
const completer = between(powershell, opening, "\n}\n\n###-end").slice(opening.length);
writeFileSync(join(src, "completer.ps1"), completer.replace("$global:_talia_Completions", "__DATA__"));
